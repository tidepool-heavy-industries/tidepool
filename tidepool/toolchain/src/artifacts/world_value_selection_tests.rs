use super::*;
use crate::cell_plan::WorldCellAdmissionSubject;
use crate::checked_cell::ProducedValueTypeInterfaces;
use crate::compiler_world::{
    CapturedCompilerSourceRoot, CapturedCompilerSources, CheckedWorldCellProgram, CompilerWorld,
    CompilerWorldCellOperand, CompilerWorldLexicalSurface, VisibleWorldBindings,
    WorldCellInputOrigin, WorldCellOperandExposure, WorldSourceSelection,
};
use crate::linked_native::{
    AcquiredNativeCode, AcquiredNativeImport, LinkedNativeTargetImport, NativeCodeGrant,
};
use crate::recovery_artifacts::PackageInterfaceValidation;
use crate::toolchain::AdmittedCompilerEndpoint;
use tidepool_extract_cmd::{
    settle_compiler_transaction_cancellable, CompilerTransactionCancellation,
    CompilerTransactionClose, CompilerTransactionOrigin, HostAdmissionCancellation,
};
use tidepool_repr::native_code::NativeCodeBody;

fn package_children(acquired: &AcquiredNativeCode) -> Vec<AcquiredNativeCode> {
    acquired
        .imports()
        .filter_map(|import| match import {
            AcquiredNativeImport::Code { acquired, .. }
                if matches!(acquired.code().body(), NativeCodeBody::Package(_)) =>
            {
                Some(acquired)
            }
            _ => None,
        })
        .collect()
}

fn package_module(acquired: &AcquiredNativeCode) -> &str {
    let NativeCodeBody::Package(body) = acquired.code().body() else {
        panic!("actual package occurrence")
    };
    &body.owner().module
}

/// Compile and seal one real World value, retaining only its issued interface.
/// Call once outside generated histories; independent issuers require separate
/// calls. No cached program owner extends the returned artifact's lifetime.
pub(crate) fn prepare_checked_value_fixture(
    generation: u64,
) -> (Arc<crate::checked_cell::CheckedValueArtifact>, Vec<u8>) {
    let ((prepared, producer_bytes), admission) = settle(|| {
        let (endpoint, world, source) = open_empty_world()?;
        let producer_bytes = endpoint.identity().producer_bytes().to_vec();
        let checked = prepare_checked(
            &endpoint,
            &world,
            &source,
            "let supplied = (7 :: Int)",
            None,
            &[(generation, "supplied")],
        )?;
        Ok((prepare_world_cell_program(checked)?, producer_bytes))
    });
    let program = prepared
        .seal(&admission)
        .expect("actual value compiler END");
    assert_eq!(program.items().len(), 1);
    let value = program.items()[0]
        .native()
        .expect("actual value native evidence")
        .value_interface_certificate()
        .expect("actual World-issued value interface");
    assert_eq!(
        value.owner(),
        tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation))
    );
    (value, producer_bytes)
}

/// Capture nominal HOME TYPE custody and then a second checked value through
/// the first value's actual operand. Both products retain the same issued child
/// nominal bindings, without assuming that term demand selects a TYPE edge.
pub(crate) fn prepare_checked_value_dependency_pair_fixture(
    first_generation: u64,
    second_generation: u64,
) -> (
    Arc<crate::checked_cell::CheckedValueArtifact>,
    Arc<crate::checked_cell::CheckedValueArtifact>,
) {
    prepare_checked_value_type_pair(
        first_generation,
        second_generation,
        ValueTypeFixture::SharedNominal,
    )
}

pub(crate) fn prepare_checked_value_captured_type_pair_fixture(
    first_generation: u64,
    second_generation: u64,
) -> (
    Arc<crate::checked_cell::CheckedValueArtifact>,
    Arc<crate::checked_cell::CheckedValueArtifact>,
) {
    prepare_checked_value_type_pair(
        first_generation,
        second_generation,
        ValueTypeFixture::CapturedNominal,
    )
}

pub(crate) fn prepare_checked_value_historical_pair_fixture() -> (
    Arc<crate::checked_cell::CheckedValueArtifact>,
    Arc<crate::checked_cell::CheckedValueArtifact>,
) {
    let (first, _) = prepare_checked_value_type_pair(601, 602, ValueTypeFixture::SharedNominal);
    let (second, _) =
        prepare_checked_value_type_pair(603, 604, ValueTypeFixture::HistoricalNominal);
    (first, second)
}

enum ValueTypeFixture {
    SharedNominal,
    CapturedNominal,
    HistoricalNominal,
}

fn prepare_checked_value_type_pair(
    first_generation: u64,
    second_generation: u64,
    kind: ValueTypeFixture,
) -> (
    Arc<crate::checked_cell::CheckedValueArtifact>,
    Arc<crate::checked_cell::CheckedValueArtifact>,
) {
    let ((endpoint, world, source, prepared), admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            match kind {
                ValueTypeFixture::HistoricalNominal => {
                    include_str!("../../tests/fixtures/world-native/WorldTypeHistorical.hs")
                }
                _ => include_str!("../../tests/fixtures/world-native/WorldTypeNominal.hs"),
            }
            .as_bytes(),
            match kind {
                ValueTypeFixture::SharedNominal | ValueTypeFixture::HistoricalNominal => None,
                ValueTypeFixture::CapturedNominal => Some(capture_declared_scaffold_sources()?),
            },
        )?;
        let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs").replace(
            "{{CELL_IMPORTS}}",
            "import qualified Module as Nominal\n{{CELL_IMPORTS}}",
        );
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            "let supplied = Nominal.token".into(),
            None,
            &[(first_generation, "supplied")],
            template.into(),
        )?;
        Ok((
            endpoint,
            world,
            source,
            prepare_world_cell_program(checked)?,
        ))
    });
    let first = prepared
        .seal(&admission)
        .expect("actual nominal value compiler END");
    let execution = first.items()[0]
        .native()
        .expect("actual nominal value execution");
    let row = execution
        .value_interface_certificate()
        .expect("actual nominal checked value");
    assert!(
        !row.type_product().dependencies().is_empty(),
        "nominal source establishes genuine HOME TYPE custody"
    );
    let world = match kind {
        ValueTypeFixture::SharedNominal | ValueTypeFixture::HistoricalNominal => world,
        ValueTypeFixture::CapturedNominal => {
            checked_value_successor(&world, &first, 0, row.clone())
        }
    };
    let operand = CompilerWorldCellOperand::from_checked_host_execution(
        &world,
        WorldCellOperandExposure::Input,
        0,
        execution,
    )
    .expect("nominal operand from its checked execution");
    let (prepared, admission) = settle(|| {
        let checked = match kind {
            ValueTypeFixture::SharedNominal | ValueTypeFixture::HistoricalNominal => {
                prepare_checked(
                    &endpoint,
                    &world,
                    &source,
                    "let supplied = input",
                    Some(operand),
                    &[(second_generation, "supplied")],
                )?
            }
            ValueTypeFixture::CapturedNominal => {
                let template =
                    include_str!("../../tests/fixtures/world-native/SelectionTemplate.hs")
                        .replace("{{OPERAND_MODULE}}", &operand.symbol().module)
                        .replace("{{OPERAND_BINDER}}", &operand.symbol().occurrence);
                let plan = crate::compiler_world::plan_cell(
                    &endpoint,
                    &world,
                    Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                        source: include_str!(
                            "../../tests/fixtures/world-native/WorldTypeCaptured.hs"
                        )
                        .into(),
                        environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
                    }),
                    Some(operand),
                )?;
                let origin =
                    CompilerTransactionOrigin::current().expect("actual compiler transaction");
                let subject = WorldCellAdmissionSubject::for_source_transaction(
                    &origin,
                    [17; 16],
                    0,
                    1,
                    1,
                    [b"captured declaration TYPE fixture".to_vec()],
                )?;
                let mut declarations = 0;
                let requests = plan
                    .items()
                    .iter()
                    .enumerate()
                    .map(|(index, item)| {
                        Ok(match item.kind() {
                            crate::cell_plan::ParsedCellPlanKind::Declaration => {
                                declarations += 1;
                                crate::cell_plan::WorldCellReservationRequest::Declaration {
                                    declaration: second_generation + 10 + index as u64,
                                }
                            }
                            crate::cell_plan::ParsedCellPlanKind::Bind => {
                                crate::cell_plan::WorldCellReservationRequest::Bind {
                                    value: second_generation,
                                    bindings: vec![(
                                        "supplied".into(),
                                        tidepool_repr::SessionVarId::from_extract(
                                            tidepool_codegen::prepared_program::session_var_id(
                                                &tidepool_repr::SessionModule::val(
                                                    tidepool_repr::Generation(second_generation),
                                                )
                                                .module_name(),
                                                "supplied",
                                            ),
                                        ),
                                    )],
                                }
                            }
                            _ => {
                                return Err(CompileError::ExtractFailed(
                                    "captured TYPE fixture has unexpected parser item".into(),
                                ))
                            }
                        })
                    })
                    .collect::<Result<Vec<_>, CompileError>>()?;
                assert!(
                    declarations > 0,
                    "fixture must issue a real authored declaration"
                );
                let reservation = plan.reserve(plan.issue_admission_token(subject, requests)?)?;
                crate::compiler_world::admit_world_cell_program(
                    &endpoint,
                    reservation,
                    source.clone(),
                    source.clone(),
                    &origin,
                )?
                .map_err(|refusal| {
                    CompileError::ExtractFailed(format!(
                        "actual captured TYPE fixture refused: {refusal:?}"
                    ))
                })?
            }
        };
        prepare_world_cell_program(checked)
    });
    let second = prepared
        .seal(&admission)
        .expect("actual dependent value compiler END");
    let second = second
        .items()
        .last()
        .expect("actual dependent checked item")
        .native()
        .expect("actual dependent value execution")
        .value_interface_certificate()
        .expect("actual dependent checked value");
    if matches!(kind, ValueTypeFixture::CapturedNominal) {
        assert!(
            second
                .type_product()
                .dependencies()
                .contains_key(&row.type_product().leaf_binding()),
            "captured nominal declaration must retain the exact input value binding"
        );
        let first_owner = crate::declaration_join::ExactModuleIdentity {
            unit: "main".into(),
            module: row.owner().module_name(),
        };
        let declaration_owner = crate::declaration_join::ExactModuleIdentity {
            unit: "main".into(),
            module: tidepool_repr::SessionModule::lib(tidepool_repr::Generation(
                second_generation + 10,
            ))
            .module_name(),
        };
        assert!(
            second
                .type_product()
                .leaf_entry()
                .requirements
                .contains(&declaration_owner),
            "B must require the actual nominal Lib owner"
        );
        let declaration = second
            .type_product()
            .dependencies()
            .values()
            .find(|dependency| dependency.entry().descriptor.owner == declaration_owner)
            .expect("complete B product retains its exact Lib dependency");
        assert!(
            matches!(
                declaration.entry().payload,
                crate::artifact_inventory::ArtifactPayload::Canonical(_)
            ) && declaration.entry().requirements.contains(&first_owner),
            "the actual canonical Lib must require the input value interface"
        );
    }
    (row, second)
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn public_world_reexport_hashes_each_home_source_only_on_first_use() {
    use crate::compiler_world::{
        query_public_module, PublicModuleQuestion, WorldAnswer, WorldModuleOrigin,
    };
    use crate::host_work::{HostWorkCounter, HostWorkObservation};
    use sha2::{Digest, Sha256};
    use tidepool_extract_cmd::InspectionNamespace;

    let facade = b"module Facade (value) where\nimport Module (value)\n";
    let definition = b"module Module where\nvalue :: Int\nvalue = 7\n";
    let ((endpoint, world, _), _) = settle(|| {
        open_world_with_named_module(
            None,
            "Facade.hs",
            facade,
            Some(module_source_root("Module.hs", definition)),
        )
    });
    let query = |module: &str, root, body: &[u8]| {
        let work = HostWorkObservation::new();
        let question = PublicModuleQuestion::structured_type(
            module.into(),
            InspectionNamespace::Value,
            "value".into(),
        );
        let (answer, _) =
            settle(|| work.scope(|| query_public_module(&endpoint, &world, question)));
        let WorldAnswer::Type {
            requested,
            defining,
            info,
        } = answer.answer()
        else {
            panic!("expected a type answer, got {:?}", answer.answer());
        };
        assert_eq!(info.expression.canonical, "Int");
        assert_eq!(requested.module, module);
        assert_eq!(
            requested.origin,
            WorldModuleOrigin::Home {
                root,
                path: format!("{module}.hs"),
                source_sha256: Sha256::digest(body).into(),
            }
        );
        assert_eq!(defining.module, "Module");
        assert_eq!(
            defining.origin,
            WorldModuleOrigin::Home {
                root: 1,
                path: "Module.hs".into(),
                source_sha256: Sha256::digest(definition).into(),
            }
        );
        work.snapshot()
            .get(HostWorkCounter::SemanticDigestInputByte)
    };
    assert_eq!(
        query("Facade", 0, facade),
        (facade.len() + definition.len()) as u64
    );
    assert_eq!(query("Module", 1, definition), 0);
    assert_eq!(query("Facade", 0, facade), 0);
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn execution_evidence_keeps_its_issuing_world_after_source_replacement() {
    // Same requested value, different captured module outside its dependencies.
    let capture = |module: &[u8]| {
        let ((prepared, domain), admission) = settle(|| {
            let (endpoint, world, source) = open_world_with_primary_and_module(None, module, None)?;
            let checked = prepare_checked(
                &endpoint,
                &world,
                &source,
                "let supplied = (7 :: Int)",
                None,
                &[(41, "supplied")],
            )?;
            Ok((prepare_world_cell_program(checked)?, *source.sha256()))
        });
        let program = prepared.seal(&admission).unwrap();
        let original = program.items()[0]
            .native_products()
            .unwrap()
            .original_execution_evidence()
            .unwrap();
        (original, Value::Bytes(domain.to_vec()))
    };
    let (first, before) = capture(b"module Module where\n");
    let (second, after) = capture(b"module Module where\n-- changed\n");
    assert_ne!(before, after);
    assert_eq!(first.preview_source_domain(), before);
    assert_eq!(second.preview_source_domain(), after);
    assert!(!first.same_recorded_facts(&second));
    assert_ne!(first.identity(), second.identity());
}

#[test]
#[ignore = "requires the declared rooted compiler service; toolchain_world_value_selection_test owns it"]
fn real_world_value_selection_preserves_physical_owner_and_item_prefix() {
    let ((endpoint, world, source, prepared), admission) = settle(|| {
        let (endpoint, world, source) = open_empty_world()?;
        let checked = prepare_checked(
            &endpoint,
            &world,
            &source,
            "let supplied = (7 :: Int)",
            None,
            &[(41, "supplied")],
        )?;
        let prepared = prepare_world_cell_program(checked)?;
        Ok((endpoint, world, source, prepared))
    });
    let supplied = prepared
        .seal(&admission)
        .expect("actual input compiler END");
    let execution = supplied.items()[0]
        .native()
        .expect("actual input native evidence")
        .clone();
    let operand = CompilerWorldCellOperand::from_checked_host_execution(
        &world,
        WorldCellOperandExposure::Input,
        1,
        &execution,
    )
    .expect("operand from the actual checked execution owner");

    for used in [false, true] {
        let ((prepared, selection), admission) = settle(|| {
            let values = &[(51, "currentSelection"), (52, "laterSelection")];
            let checked = if used {
                prepare_checked(
                    &endpoint,
                    &world,
                    &source,
                    include_str!("../../tests/fixtures/world-native/SelectionUsed.hs"),
                    Some(operand.clone()),
                    values,
                )
            } else {
                // Availability alone supplies no lexical helper or value demand.
                prepare_checked_with_template(
                    &endpoint,
                    &world,
                    &source,
                    include_str!("../../tests/fixtures/world-native/SelectionUnused.hs").into(),
                    Some(operand.clone()),
                    values,
                    include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into(),
                )
            }?;
            assert_eq!(checked.stages().len(), 1);
            assert_eq!(checked.stages()[0].ordinals(), &[0, 1]);
            let inputs = checked.item(0).unwrap().selected_runtime_inputs();
            if used {
                let [selected] = inputs.inputs() else {
                    panic!("one selected operand")
                };
                assert_eq!(selected.origin(), WorldCellInputOrigin::CellOperand);
                assert_eq!(selected.session_var(), operand.session_var());
                assert!(Arc::ptr_eq(
                    selected.checked_row().unwrap(),
                    operand.checked_row()
                ));
            } else {
                assert!(inputs.inputs().is_empty());
                assert!(checked.stages()[0].runtime_rows().is_empty());
            }
            assert_eq!(
                checked.stages()[0].compiler_rows().len(),
                usize::from(used),
                "only the original used operand is a compiler TYPE selection"
            );
            let selection = assert_physical_selection(&checked, Some(operand.as_ref()))?
                .expect("actual operand selection expectation");
            Ok((prepare_world_cell_program(checked)?, selection))
        });
        let program = prepared
            .seal(&admission)
            .expect("actual selected native END");
        let first = program.items()[0]
            .native_products()
            .expect("first target owner");
        let second = program.items()[1]
            .native_products()
            .expect("second target owner");
        let first_target = first.linked_native_target().expect("first actual target");
        let second_target = second.linked_native_target().expect("second actual target");
        let first_packages = first_target
            .imports()
            .iter()
            .filter_map(|import| match import {
                LinkedNativeTargetImport::Code { acquired, .. }
                    if matches!(acquired.code().body(), NativeCodeBody::Package(_)) =>
                {
                    Some(package_module(acquired))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            !first_packages.is_empty(),
            "World declaration item demands actual package roots"
        );
        assert!(
            first_target.acquired().len() > 0,
            "first item selects executable code"
        );
        let prefix = program.items()[1].compiler_context();
        assert!(
            prefix
                .compiler_source_support()
                .acquired_native_closures()
                .contains_owner(first_target.closure()),
            "prepared prefix retains the exact prior acquired owner independently of the second target demand"
        );
        for acquired in first_target.acquired() {
            let NativeCodeGrant::Home {
                binding, product, ..
            } = acquired.grant()
            else {
                continue;
            };
            if let Some(common) = second_target.closure().home(binding) {
                assert_eq!(common.code().id(), acquired.code().id());
                let NativeCodeGrant::Home {
                    product: second_product,
                    ..
                } = common.grant()
                else {
                    panic!("common HOME occurrence")
                };
                assert!(second_product.same_issuance(product));
            }
        }
        let requires_operand = program.items().iter().any(|item| {
            item.native()
                .expect("executable item")
                .required_native_imports()
                .any(|(symbol, generation)| {
                    symbol == operand.symbol() && generation == operand.generation()
                })
        });
        assert_eq!(requires_operand, used);
        assert_eq!(
            requires_operand, selection.runtime_demanded,
            "native imports agree with runtime demand independently of compiler TYPE selection"
        );
    }

    // Stage-selected inputs borrow exact TYPE from either an explicit operand
    // or visible World rows, independently of lowered runtime demand. This
    // owning libtest must exercise its cfg(test) admission mutations directly;
    // runtime tests link the production toolchain library. The preparation and
    // admission callbacks below execute synchronously on this thread.
    let controls_before = crate::declaration_context::borrowed_type_admission_control_count();
    let selection_controls_before =
        crate::certified_products::omitted_value_selection_control_count();
    let ((prepared, checked), admission) = settle(|| {
        let visible = world.with_visible_host_bindings(
            0,
            [
                crate::compiler_world::CompilerWorldHostBinding::from_checked_execution(
                    "supplied",
                    operand.symbol(),
                    operand.session_var(),
                    1,
                    Arc::clone(&execution),
                ),
            ],
        )?;
        let plan = crate::compiler_world::plan_cell(
            &endpoint,
            visible.world(),
            Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                source: "borrowedCapture :: Int\nborrowedCapture = supplied\n".into(),
                environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(
                    include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into(),
                ),
            }),
            None,
        )?;
        assert_eq!(plan.items().len(), 1, "one authored native capture");
        assert!(
            plan.operand().is_none(),
            "the visible value is not an explicit operand"
        );
        let origin = CompilerTransactionOrigin::current().expect("actual compiler transaction");
        let subject = WorldCellAdmissionSubject::for_source_transaction(
            &origin,
            [17; 16],
            0,
            1,
            1,
            [b"visible prior-request TYPE admission control".to_vec()],
        )?;
        let reservation = plan.reserve(plan.issue_admission_token(
            subject,
            vec![crate::cell_plan::WorldCellReservationRequest::Declaration { declaration: 61 }],
        )?)?;
        let checked = crate::compiler_world::admit_world_cell_program(
            &endpoint,
            reservation,
            source.clone(),
            source.clone(),
            &origin,
        )?
        .map_err(|refusal| {
            CompileError::ExtractFailed(format!(
                "actual visible-value declaration refused: {refusal:?}"
            ))
        })?;
        let owner = crate::declaration_join::ExactModuleIdentity {
            unit: operand.symbol().unit.clone(),
            module: operand.symbol().module.clone(),
        };
        assert!(
            checked
                .primary_context()
                .compiler_source_support()
                .implementation_entry(&owner)
                .is_none(),
            "the visible value must remain outside the request primary TYPE selection"
        );
        let inputs = checked.item(0).unwrap().selected_runtime_inputs();
        let [selected] = inputs.inputs() else {
            panic!("one declared capture")
        };
        assert_eq!(selected.origin(), WorldCellInputOrigin::BaseWorld);
        assert_eq!(selected.session_var(), operand.session_var());
        assert_eq!(selected.defining_scope(), operand.defining_scope());
        assert!(Arc::ptr_eq(
            selected.checked_row().unwrap(),
            operand.checked_row()
        ));
        Ok((prepare_world_cell_program(Arc::clone(&checked))?, checked))
    });
    let program = prepared
        .seal(&admission)
        .expect("actual visible-value declaration END");
    checked.assert_actual_base_world_row_refusals();
    assert!(
        crate::certified_products::omitted_value_selection_control_count()
            > selection_controls_before,
        "actual captured BaseWorld TYPE must reject omitted compiler selection"
    );
    assert_eq!(program.items().len(), 1);
    assert!(program.items()[0]
        .checked_item()
        .planned_declaration()
        .is_some());
    assert!(
        crate::declaration_context::borrowed_type_admission_control_count() > controls_before,
        "the visible prior-request declaration must execute exact, omitted, and changed TYPE admission controls"
    );
    // A declaration has no typed segment. Its exact item and context must
    // still refuse a discard step claiming the same cell and ordinal.
    let declaration = &program.items()[0];
    assert!(program.typed_segments().is_empty());
    let mistagged = crate::checked_cell::CellProgramItem {
        context: crate::checked_cell::CellProgramItemContext {
            context: Arc::clone(declaration.compiler_context()),
            source_lexical: declaration.source_lexical().to_vec(),
        },
        step: crate::checked_cell::CellProgramStep::PureDiscard(declaration.checked_item().clone()),
    };
    assert!(
        crate::checked_cell::CellProgram::seal(Arc::clone(program.checked_cell()), vec![mistagged])
            .is_err(),
        "a discard cannot stand in for a checked declaration"
    );
    enum InputFixture {
        AvailableOperand,
        ImportedOperand,
        VisibleBinding,
    }
    for (body, input, expected_compiler_rows) in [
        ("(1 :: Int)", InputFixture::AvailableOperand, 0),
        ("(input :: Int)", InputFixture::ImportedOperand, 1),
        ("(supplied :: Int)", InputFixture::VisibleBinding, 1),
    ] {
        let (prepared, admission) = settle(|| {
            let visible = world.with_visible_host_bindings(
                0,
                [
                    crate::compiler_world::CompilerWorldHostBinding::from_checked_execution(
                        "supplied",
                        operand.symbol(),
                        operand.session_var(),
                        1,
                        Arc::clone(&execution),
                    ),
                ],
            )?;
            let checked = match input {
                InputFixture::AvailableOperand => prepare_checked_with_template(
                    &endpoint,
                    &world,
                    &source,
                    body.into(),
                    Some(Arc::clone(&operand)),
                    &[],
                    include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into(),
                ),
                InputFixture::ImportedOperand => prepare_checked(
                    &endpoint,
                    &world,
                    &source,
                    body,
                    Some(Arc::clone(&operand)),
                    &[],
                ),
                InputFixture::VisibleBinding => {
                    prepare_checked(&endpoint, visible.world(), &source, body, None, &[])
                }
            }?;
            assert_eq!(
                checked.reservation().plan().operand().is_some(),
                !matches!(input, InputFixture::VisibleBinding),
                "unused operand remains available in the actual request"
            );
            assert_eq!(checked.stages().len(), 1);
            let stage = &checked.stages()[0];
            assert_eq!(stage.compiler_rows().len(), expected_compiler_rows);
            assert!(stage.runtime_rows().is_empty());
            assert!(checked
                .items()
                .iter()
                .all(|item| item.selected_runtime_inputs().inputs().is_empty()));
            let imports = crate::checked_cell::CheckedValueImportAuthority::from_world_stage(
                &checked, stage,
            )?;
            assert_eq!(imports.value_owners().len(), expected_compiler_rows);
            prepare_world_cell_program(checked)
        });
        let program = prepared
            .seal(&admission)
            .expect("compiler-only TYPE capture seals without a runtime root");
        assert_eq!(program.items().len(), 1);
        let item = &program.items()[0];
        assert_eq!(
            item.checked_item().requirement(),
            crate::checked_cell::CheckedItemRequirement::PureDiscard
        );
        assert!(item.checked_item().pure_discard_warnings().is_some());
        assert!(item.native().is_none());
        assert!(item.native_turn_bytes().is_none());
        assert!(item.native_products().is_none());
        let files = program
            .world_program()
            .captured_files()
            .keys()
            .filter_map(|path| path.strip_prefix("item-0").ok())
            .collect::<Vec<_>>();
        assert_eq!(files, [std::path::Path::new("world-item.cbor")]);
    }

    // The checked prefix keeps all three positions. Only the effectful
    // observation in the middle owns a compiled entry.
    let (prepared, admission) = settle(|| {
        let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs")
            .replace("{{CELL_DECLS}}", "instance TidepoolCellExpression (Eff '[] Int) where\n  __tidepoolCellExpression action = action >> pure ()\n{{CELL_DECLS}}");
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            "(error \"discarded\" :: Int)\n(pure 1 :: Eff '[] Int)\n(2 :: Int)\n".into(),
            None,
            &[],
            template,
        )?;
        checked.assert_rejects_reclassified_observation();
        prepare_world_cell_program(checked)
    });
    let program = prepared.seal(&admission).unwrap();
    let [first, middle, last] = program.items() else {
        panic!("three ordered observations")
    };
    let first = first.checked_item();
    let last = last.checked_item();
    let start = first.initial_prefix().unwrap();
    assert!(start.append_pure_discard(last.clone()).is_err());
    let step = start.append_pure_discard(first.clone()).unwrap();
    assert!(step
        .append_pure_discard(middle.checked_item().clone())
        .is_err());
    let step = step.append(Arc::clone(middle.native().unwrap())).unwrap();
    assert_eq!(
        step.append_pure_discard(last.clone()).unwrap().next_item(),
        3
    );

    let frontier = world.private_frontier();
    let before = program.item_successor(&world, first, []).unwrap();
    assert!(!frontier.matches_world(before.world()));
    assert!(Arc::ptr_eq(
        world.restoration(),
        before.world().restoration()
    ));
    assert!(before.world().last_admission_residency().unwrap().is_some());
    assert!(matches!(
        program.item_successor(before.world(), last, []),
        Err(CompileError::ExtractFailed(_))
    ));
    let extra = crate::compiler_world::CompilerWorldBinding::from_checked_value(
        "supplied",
        operand.symbol(),
        operand.session_var(),
        0,
        execution.value_interface_certificate().unwrap(),
    );
    assert!(matches!(
        program.item_successor(&world, first, [extra]),
        Err(CompileError::ExtractFailed(_))
    ));
    let action = program
        .item_successor(before.world(), middle.checked_item(), [])
        .unwrap();
    let issued = middle
        .compiler_context()
        .compiler_source_support()
        .acquired_native_closures();
    assert!(!issued.is_empty(), "effect must acquire new native support");
    assert!(!Arc::ptr_eq(
        before.world().restoration(),
        action.world().restoration()
    ));
    assert!(action.world().last_admission_residency().unwrap().is_none());
    let terminal = program.item_successor(action.world(), last, []).unwrap();
    assert!(Arc::ptr_eq(
        action.world().restoration(),
        terminal.world().restoration()
    ));
    let completed = frontier.complete_program(&program, &terminal).unwrap();
    assert!(!completed.matches_world(action.world()));
    let progress = completed.publication();
    assert!(matches!(
        world.promote_private_bindings(&world, action.world(), 0, &progress, None, []),
        Err(CompileError::ExtractFailed(_))
    ));
    let published = world
        .promote_private_bindings(&world, terminal.world(), 0, &progress, None, [])
        .unwrap();
    assert_eq!(published.logical_id(), terminal.world().logical_id());
    settle(|| {
        crate::compiler_world::assert_observation_completion(
            action.world(),
            &published,
            issued,
            &endpoint,
        )
    });
    let observation = crate::host_work::HostWorkObservation::new();
    let unchanged = observation
        .scope(|| {
            published.promote_private_bindings(&world, terminal.world(), 0, &progress, None, [])
        })
        .unwrap();
    assert_eq!(
        observation
            .snapshot()
            .get(crate::host_work::HostWorkCounter::SupportClose),
        0
    );
    assert!(Arc::ptr_eq(
        published.restoration(),
        unchanged.restoration()
    ));
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn same_cell_nominal_values_share_only_their_issued_type_dependencies() {
    let (prepared, admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            include_bytes!("../../tests/fixtures/world-native/WorldTypeNominal.hs"),
            None,
        )?;
        let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs").replace(
            "{{CELL_IMPORTS}}",
            "import qualified Module as Nominal\n{{CELL_IMPORTS}}",
        );
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            "let firstToken = Nominal.token\nlet secondToken = Nominal.token".into(),
            None,
            &[(51, "firstToken"), (52, "secondToken")],
            template,
        )?;
        assert_eq!(checked.stages().len(), 1);
        prepare_world_cell_program(checked)
    });
    let program = prepared.seal(&admission).unwrap();
    let values = program
        .items()
        .iter()
        .map(|item| {
            item.native()
                .unwrap()
                .value_interface_certificate()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let [first, second] = values.as_slice() else {
        panic!("two independent value outputs")
    };
    let first_leaf = first.type_product().test_leaf_row_owner();
    let second_leaf = second.type_product().test_leaf_row_owner();
    assert!(!std::sync::Weak::ptr_eq(&first_leaf, &second_leaf));
    let dependencies = first.type_product().dependencies();
    assert!(!dependencies.is_empty());
    assert_eq!(
        dependencies.len(),
        second.type_product().dependencies().len()
    );
    for (binding, row) in dependencies {
        let sibling = &second.type_product().dependencies()[binding];
        assert!(row.entry().same_issued_facts(sibling.entry()));
        assert!(std::sync::Weak::ptr_eq(
            &row.test_row_owner(),
            &sibling.test_row_owner()
        ));
        for part in row.parts().unwrap() {
            assert!(!part.path.try_exists().unwrap());
        }
    }
    let shared = dependencies.values().next().unwrap().test_row_owner();
    let survivor = second.clone();
    drop(values);
    drop(program);
    assert!(first_leaf.upgrade().is_none());
    assert!(shared.upgrade().is_some());
    assert!(second_leaf.upgrade().is_some());
    drop(survivor);
    assert!(shared.upgrade().is_none());
    assert!(second_leaf.upgrade().is_none());
}

#[test]
#[ignore = "requires the declared rooted compiler service; toolchain_world_produced_value_prefix_test owns it"]
fn real_world_produced_value_prefix_preserves_closed_indexes_without_an_operand() {
    let ((prepared, foreign_operation), admission) = settle(|| {
        let (endpoint, world, source) = open_empty_world()?;
        let checked = prepare_checked(
            &endpoint,
            &world,
            &source,
            include_str!("../../tests/fixtures/world-native/SelectionUnused.hs"),
            None,
            &[(51, "currentSelection"), (52, "laterSelection")],
        )?;
        assert_eq!(checked.stages().len(), 1);
        assert_eq!(checked.stages()[0].ordinals(), &[0, 1]);
        assert!(checked
            .items()
            .iter()
            .all(|item| item.selected_runtime_inputs().inputs().is_empty()));
        assert_physical_selection(&checked, None)?;
        let operation = Arc::clone(&checked.validation().inventory);
        Ok((prepare_world_cell_program(checked)?, operation))
    });
    let program = prepared
        .seal(&admission)
        .expect("independent produced-value prefix reaches actual compiler END");
    assert_eq!(program.items().len(), 2);
    let foreign_inventory = program.items()[0]
        .compiler_context()
        .artifact_view()
        .inventory();

    let (prepared, admission) = settle(|| {
        let (endpoint, world, source) = open_empty_world()?;
        let checked = prepare_checked(
            &endpoint,
            &world,
            &source,
            "let currentSelection = (1 :: Int)\nlet laterSelection = (2 :: Int)\nlet dependentSelection = laterSelection + 1\n",
            None,
            &[
                (51, "currentSelection"),
                (52, "laterSelection"),
                (53, "dependentSelection"),
            ],
        )?;
        assert_private_future_dependency(&checked, foreign_inventory, &foreign_operation)?;
        prepare_world_cell_program(checked)
    });
    let program = prepared
        .seal(&admission)
        .expect("private future-value history reaches actual compiler END");
    assert_eq!(program.items().len(), 3);
}

fn assert_private_future_dependency(
    checked: &Arc<CheckedWorldCellProgram>,
    foreign_inventory: &crate::artifact_inventory::ArtifactInventory,
    foreign_operation: &Arc<tidepool_repr::execution_schema::InventoryOperation>,
) -> Result<(), CompileError> {
    use crate::artifact_inventory::{
        ArtifactBindingNode, ArtifactDependency, NativeRequirementRoot,
    };
    use certified_products::tests::ActualItemProofObservation;
    assert_eq!(checked.stages().len(), 1);
    assert_eq!(checked.stages()[0].ordinals(), &[0, 1, 2]);
    let mut validation =
        PackageInterfaceValidation::with_inventory(checked.validation().inventory.clone());
    let produced = crate::checked_cell::CheckedValueInputs::capture_world_produced_types(
        checked,
        &mut validation,
    )?;
    let physical = produced.for_segment(0..3)?;
    let later = physical.current_interface(52)?.artifact_id();
    let before_segment = ActualItemProofObservation::capture();
    let pending = crate::declaration_context::WorldProgramContinuation::begin(checked).open_next(
        checked,
        &physical,
        &mut validation,
        &mut |_| {},
    )?;
    ActualItemProofObservation::capture().assert_issued_after(&before_segment);
    let segment = pending.segment();
    let stage = segment.originals.captured_stage();
    let stage_packages = segment.originals.package_availability().clone();
    assert!(!Arc::ptr_eq(foreign_operation, &validation.inventory));
    let mut future_edges = BTreeSet::new();
    for availability in stage.source_selection().issued_native_availability() {
        for offer in availability.offers().filter(|offer| offer.is_full()) {
            let graph = offer
                .proof()
                .expect("Full has its issued proof")
                .selection
                .graph_selection();
            for scope in &graph.selections {
                for (source, target, edge) in &scope.dependencies {
                    if let (
                        ArtifactBindingNode::Group(group),
                        ArtifactBindingNode::Artifact(value),
                        ArtifactDependency::NativeBinding {
                            generation: 52,
                            namespace,
                            occurrence,
                            record_parent: None,
                            ..
                        },
                    ) = (source, target, edge)
                    {
                        if value.artifact == later
                            && namespace == "value"
                            && occurrence == "laterSelection"
                        {
                            future_edges.insert((*group, *value));
                        }
                    }
                }
            }
        }
    }
    assert!(!future_edges.is_empty(),
        "the actual physical Full offer must retain a native body edge to the second produced VALUE");
    assert!(stage.issued_artifacts().selected_native_groups().is_empty());
    tracing::debug!(?future_edges, "actual private future VALUE dependency");

    let items = (0..3)
        .map(|index| {
            let relative = PathBuf::from(format!("item-{index}"));
            let path = checked
                .item(index)
                .expect("actual checked item")
                .executable()
                .expect("actual executable item")
                .manifest()
                .keys()
                .find(|path| {
                    path.to_str()
                        .is_some_and(|path| path.ends_with(".prepared.cbor"))
                })
                .expect("actual prepared output");
            let bytes = crate::checked_cell::world_output_bytes(checked, &relative.join(path))?;
            let artifact = crate::prepared_artifact::PreparedArtifact::parse_shared(
                Arc::new(bytes.as_ref().to_vec()),
                &crate::prepared_artifact::production_requirements()?,
                DecodeLimits::default(),
            )?;
            let receipt = certified_products::decode_segment_item_with_operation(
                crate::checked_cell::world_output_bytes(
                    checked,
                    &relative.join("certified-products.cbor"),
                )?,
                &validation.inventory,
            )
            .map_err(compiler_evidence_failure)?;
            Ok((artifact, receipt))
        })
        .collect::<Result<Vec<_>, CompileError>>()?;
    let inventory = stage.issued_artifacts().inventory();
    let mut cursor = segment
        .originals
        .bound_artifacts()
        .map_err(compiler_evidence_failure)?;
    let mut native_cursor = segment.native_prefix_artifacts()?;
    for (index, (artifact, receipt)) in items.iter().enumerate() {
        let item_types = physical.for_item(index)?;
        let mut refusal_cursor = cursor.clone();
        let before_item = ActualItemProofObservation::capture();
        let (certified, _, packages, package_selection) = segment
            .originals
            .select_item(
                &mut cursor,
                receipt.clone(),
                &artifact.bind_package_program(),
                Some(&item_types),
                &mut validation,
            )
            .map_err(compiler_evidence_failure)?;
        before_item.assert_item_reuses_segment(&segment.originals, &certified);
        assert_eq!(segment.originals.package_availability(), &stage_packages);
        for (owner, witness) in &receipt.packages {
            assert_eq!(
                stage_packages.get(owner).map(|token| token.sha256()),
                Some(&witness.sha256),
                "this actual workload observes packages already owned by its segment"
            );
        }
        assert!(
            packages.is_empty(),
            "observing an already owned package does not add item package state"
        );
        assert!(Arc::ptr_eq(certified.captured_stage(), stage));
        let expected_prefix = (51..=51 + index as u64)
            .map(|generation| {
                Ok((
                    crate::declaration_join::ExactModuleIdentity {
                        unit: "main".into(),
                        module: tidepool_repr::SessionModule::val(tidepool_repr::Generation(
                            generation,
                        ))
                        .module_name(),
                    },
                    physical.current_interface(generation)?.artifact_id(),
                ))
            })
            .collect::<Result<Vec<_>, CompileError>>()?;
        assert_item_prefix_keeps_closed_indexes(&certified, &expected_prefix)?;
        let entry = crate::checked_cell::CheckedTypedEntry::issue_world_item(
            checked,
            index,
            &artifact.bind_package_program(),
            &segment.source().generated_source_owner(),
            &certified.data().recovery_products,
            &physical,
        )?;
        let entry_key = entry.native_group_key().unwrap();
        let values = segment
            .originals
            .selected_value_entries(&certified.data().value_interfaces)
            .cloned()
            .collect::<Vec<_>>();
        let catalog = segment_package_availability(&segment.originals, &packages);
        let before_target = inventory.metrics().issued_scope_nodes;
        let target_cursor = native_cursor.clone();
        let target = inventory.select_native_target(
            certified.physical_cohort(),
            package_selection.authenticated_imports().clone(),
            Some(entry.clone()),
            Some(&target_cursor),
            &values,
            &catalog,
            &mut validation,
        )?;
        assert_eq!(inventory.metrics().issued_scope_nodes, before_target);
        native_cursor = target.artifacts().clone();
        assert!(native_cursor.selected_native_groups().contains(&entry_key));
        if index == 0 {
            let before_refused_items = ActualItemProofObservation::capture();
            let before_refused_scopes = inventory.metrics().issued_scope_nodes;
            let before_foreign_work = foreign_operation.work_usage().unwrap();
            let foreign_item = segment.originals.select_item(
                &mut refusal_cursor,
                receipt.clone(),
                &artifact.bind_package_program(),
                Some(&item_types),
                &mut PackageInterfaceValidation::with_inventory(Arc::clone(foreign_operation)),
            );
            assert!(matches!(
                foreign_item,
                Err(certified_products::CertificationError::Mismatch(
                    "segment inventory accounting owner"
                ))
            ));
            assert_eq!(foreign_operation.work_usage().unwrap(), before_foreign_work);
            before_refused_items.assert_item_reuses_segment(&segment.originals, &certified);
            assert_eq!(
                inventory.metrics().issued_scope_nodes,
                before_refused_scopes
            );

            let (unused_owner, unused_token) = stage_packages
                .iter()
                .find(|(owner, _)| {
                    !receipt.globals.iter().any(|global| {
                        matches!(&global.owner,
                        certified_products::ReceiptImportOwner::Package {unit, module, ..}
                        if unit == &owner.0 && module == &owner.1)
                    }) && !artifact
                        .prepared_shared()
                        .bindings()
                        .iter()
                        .flat_map(|group| match group {
                            tidepool_repr::execution_schema::Group::NonRecursive(top) => {
                                std::slice::from_ref(top)
                            }
                            tidepool_repr::execution_schema::Group::Recursive(tops) => {
                                tops.as_slice()
                            }
                        })
                        .any(|top| {
                            top.identity.unit == owner.0
                                && top.identity.module == owner.1
                                && top.identity.namespace == "value"
                        })
                })
                .expect("the actual segment owns a package unused by its first target");
            assert!(!receipt.packages.contains_key(unused_owner));
            let mut unused_package = receipt.clone();
            let directory = tempfile::tempdir().unwrap();
            let selected_path = directory.path().join("unused.hi");
            std::fs::write(&selected_path, unused_token.bytes().as_ref()).unwrap();
            unused_package.packages.insert(
                unused_owner.clone(),
                certified_products::PackageInterfaceWitness {
                    selected_path,
                    sha256: *unused_token.sha256(),
                },
            );
            let unused_item = segment.originals.select_item(
                &mut refusal_cursor,
                unused_package,
                &artifact.bind_package_program(),
                Some(&item_types),
                &mut validation,
            );
            assert!(matches!(
                unused_item,
                Err(certified_products::CertificationError::Mismatch(
                    "item package has no target demand"
                ))
            ));
            before_refused_items.assert_item_reuses_segment(&segment.originals, &certified);
            assert_eq!(
                inventory.metrics().issued_scope_nodes,
                before_refused_scopes
            );
            assert_eq!(segment.originals.package_availability(), &stage_packages);

            // Both refusals leave the same actual prefix ready for this item.
            let before_retry = ActualItemProofObservation::capture();
            let (retried, _, retry_packages, _) = segment
                .originals
                .select_item(
                    &mut refusal_cursor,
                    receipt.clone(),
                    &artifact.bind_package_program(),
                    Some(&item_types),
                    &mut validation,
                )
                .map_err(compiler_evidence_failure)?;
            before_retry.assert_item_reuses_segment(&segment.originals, &retried);
            assert!(Arc::ptr_eq(
                retried.captured_stage(),
                certified.captured_stage()
            ));
            assert_eq!(
                retried.compiler_inputs().role_projection(),
                certified.compiler_inputs().role_projection(),
            );
            assert_eq!(retry_packages, packages);

            let before_foreign = foreign_inventory.metrics().issued_scope_nodes;
            let before_original = inventory.metrics().issued_scope_nodes;
            let cursor_before_foreign = target_cursor.capture_graph_selection();
            let foreign = foreign_inventory.select_native_target(
                certified.physical_cohort(),
                package_selection.authenticated_imports().clone(),
                Some(entry),
                Some(&target_cursor),
                &values,
                &catalog,
                &mut validation,
            );
            assert!(
                matches!(foreign, Err(CompileError::ExtractFailed(ref detail))
                if detail == "artifact inventory: target belongs to another inventory")
            );
            assert_eq!(inventory.metrics().issued_scope_nodes, before_original);
            assert_eq!(
                foreign_inventory.metrics().issued_scope_nodes,
                before_foreign
            );
            assert_eq!(
                target_cursor.capture_graph_selection(),
                cursor_before_foreign
            );
            assert!(native_cursor.artifact_ids().contains(&later));
            assert!(!native_cursor.contains_namespace_artifact(later));
            let roots = native_cursor
                .selected_native_groups()
                .into_iter()
                .map(|group| NativeRequirementRoot::Group {
                    artifact: group.artifact,
                    original_ordinal: group.original_ordinal,
                })
                .collect::<Vec<_>>();
            assert!(native_cursor
                .native_binding_requirements_from_roots(&roots)?
                .iter()
                .all(|required| required.artifact_id != later));
            assert!(!certified
                .source_selection()
                .interface_only_artifact(&crate::declaration_join::ExactModuleIdentity {
                    unit: "main".into(),
                    module: tidepool_repr::SessionModule::val(tidepool_repr::Generation(52))
                        .module_name(),
                })
                .is_some());
            let (later_artifact, later_receipt) = &items[2];
            let observed = certified_products::AuthenticatedTargetImports::issue(
                later_artifact.prepared_shared(),
                &later_receipt.globals,
                &validation.inventory,
            )
            .map_err(compiler_evidence_failure)?;
            let later_entry = crate::checked_cell::CheckedTypedEntry::issue_world_item(
                checked,
                2,
                &later_artifact.bind_package_program(),
                &segment.source().generated_source_owner(),
                &certified.data().recovery_products,
                &physical,
            )?;
            let before_refusal = inventory.metrics().issued_scope_nodes;
            let refusal = inventory.select_native_target(
                certified.physical_cohort(),
                observed,
                Some(later_entry),
                Some(&native_cursor),
                &values,
                &catalog,
                &mut validation,
            );
            assert!(
                matches!(refusal, Err(CompileError::ExtractFailed(ref detail))
                if detail == "artifact inventory: target reaches a future value interface"),
                "the actual dependent target must refuse its private future VALUE: {refusal:?}"
            );
            assert_eq!(inventory.metrics().issued_scope_nodes, before_refusal);
        }
        if index == 2 {
            assert!(native_cursor.artifact_ids().contains(&later));
            assert!(native_cursor
                .binding_dependencies()
                .iter()
                .any(|(source, target, edge)| {
                    matches!((source, target, edge),
                    (ArtifactBindingNode::Group(group), ArtifactBindingNode::Artifact(value),
                        ArtifactDependency::NativeBinding { generation: 52, occurrence, .. })
                    if future_edges.contains(&(*group, *value)) && occurrence == "laterSelection")
                }));
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the declared rooted compiler service; toolchain_package_occurrence_linkage_tests owns it"]
fn real_world_package_item_keeps_exact_roots_for_a_later_cell() {
    let ((endpoint, world, source, prepared), admission) = settle(|| {
        // A live split stage requires a fresh HOME support module alongside the target.
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            include_bytes!("../../tests/fixtures/world-native/PriorSourceModule.hs"),
            None,
        )?;
        let checked = prepare_package_checked(
            &endpoint,
            &world,
            &source,
            include_str!("../../tests/fixtures/world-native/PackageWorldItem.hs"),
            &[(41, "supplied")],
        )?;
        assert_eq!(checked.stages().len(), 1);
        assert_eq!(checked.stages()[0].ordinals(), &[0]);
        let prepared = prepare_world_cell_program(checked)?;
        Ok((endpoint, world, source, prepared))
    });
    let issued = Arc::clone(&prepared.final_packages);
    let first = prepared
        .seal(&admission)
        .expect("package-using World item reaches native END");
    // A fresh value generation needs new roots but can borrow the entire
    // envelope inventory through the retained relation.
    let observation = crate::host_work::HostWorkObservation::new();
    let (repeat, repeat_admission) = settle(|| {
        let checked = prepare_package_checked(
            &endpoint,
            &world,
            &source,
            include_str!("../../tests/fixtures/world-native/PackageWorldItem.hs"),
            &[(42, "supplied")],
        )?;
        observation.scope(|| prepare_world_cell_program(checked))
    });
    let hits = observation
        .snapshot()
        .get(crate::host_work::HostWorkCounter::WorldPackageBodyReuse);
    assert!(
        hits > 0,
        "a fresh World receipt should reuse admitted package parses"
    );
    assert_eq!(hits, repeat.final_packages.len() as u64);
    use crate::host_work::HostWorkCounter;
    let counts = observation.snapshot();
    let rows = counts.get(HostWorkCounter::WorldPackageRelationRowReuse);
    assert!(
        rows > 0,
        "the repeated stage must consume its held occurrence relation"
    );
    assert_eq!(
        rows,
        counts.get(HostWorkCounter::WorldPackageOccurrenceReuse)
    );
    assert_eq!(hits, counts.get(HostWorkCounter::WorldPackageProductReuse));
    assert_eq!(
        issued
            .iter()
            .map(|p| p.import_interfaces().len() as u64)
            .sum::<u64>(),
        counts.get(HostWorkCounter::WorldPackageImportReuse)
    );
    assert!(Arc::ptr_eq(&issued, &repeat.final_packages));
    repeat
        .checked_cell()
        .world_program()
        .assert_package_offer_bounds(first.world_program(), &repeat.final_packages);
    repeat
        .seal(&repeat_admission)
        .expect("warm package receipt seals");
    // A preceding item gives the same surviving target a different
    // ordinal interval. The table and its products survive that shift.
    let body = include_str!("../../tests/fixtures/world-native/PackageWorldItem.hs");
    let (pair, pair_admission) = settle(|| {
        let checked = prepare_package_checked(
            &endpoint,
            &world,
            &source,
            &format!("let prefix = reverse [1,2,3] :: [Int]\n{body}"),
            &[(43, "prefix"), (44, "supplied")],
        )?;
        assert_eq!(checked.stages()[0].ordinals(), &[0, 1]);
        prepare_world_cell_program(checked)
    });
    let table_products = Arc::clone(&pair.final_packages);
    let pair = pair
        .seal(&pair_admission)
        .expect("two-target package proof");
    assert!(pair.items()[0]
        .native_products()
        .unwrap()
        .linked_native_target()
        .unwrap()
        .acquired()
        .any(|item| matches!(item.code().body(), NativeCodeBody::Package(_))));
    let observation = crate::host_work::HostWorkObservation::new();
    let (shifted, shifted_admission) = settle(|| {
        let checked =
            prepare_package_checked(&endpoint, &world, &source, body, &[(45, "supplied")])?;
        observation.scope(|| prepare_world_cell_program(checked))
    });
    let counts = observation.snapshot();
    assert_eq!(
        counts.get(HostWorkCounter::WorldPackageRelationRowReuse),
        rows
    );
    assert_eq!(
        counts.get(HostWorkCounter::WorldPackageOccurrenceReuse),
        rows
    );
    assert_eq!(counts.get(HostWorkCounter::WorldPackageProductReuse), hits);
    assert_eq!(shifted.final_packages.len(), issued.len());
    assert!(shifted.final_packages.iter().all(|selected| table_products
        .iter()
        .any(|prior| Arc::ptr_eq(prior, selected))));
    shifted
        .seal(&shifted_admission)
        .expect("single target rebound after preceding item");

    assert_eq!(first.items().len(), 1);
    let products = first.items()[0]
        .native_products()
        .expect("package item owns native products");
    let selected = products
        .linked_native_target()
        .expect("package item owns actual linked selection");
    assert_eq!(
        products
            .native_source_products()
            .expect("item source products resolve through item issuer")
            .target()
            .definitions()
            .globals()
            .len(),
        selected.imports().len(),
        "item target retains one selected link per physical global"
    );
    let package_roots = selected
        .imports()
        .iter()
        .filter_map(|import| match import {
            LinkedNativeTargetImport::Code { acquired, .. }
                if matches!(acquired.code().body(), NativeCodeBody::Package(_)) =>
            {
                Some(package_module(acquired))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        package_roots.len(),
        3,
        "Data.List.sort retains three ordered package roots: {package_roots:?}"
    );
    assert!(
        package_roots.iter().all(|owner| owner.ends_with("Resume")),
        "ordered roots retain issued package owners: {package_roots:?}"
    );
    let home_rows = selected
        .acquired()
        .filter(|acquired| {
            matches!(acquired.code().body(), NativeCodeBody::Home(_))
                && package_children(acquired)
                    .iter()
                    .map(package_module)
                    .eq(["GHC.Classes", "GHC.Internal.Data.OldList"])
        })
        .collect::<Vec<_>>();
    assert_eq!(home_rows.len(), 1, "one package-using HOME declaration");
    let NativeCodeGrant::Home { binding, .. } = home_rows[0].grant() else {
        panic!("actual HOME declaration")
    };
    assert_eq!(binding.original_ordinal, 0);
    let home_packages = package_children(&home_rows[0]);
    assert_eq!(home_packages.len(), 2);
    assert_eq!(package_module(&home_packages[0]), "GHC.Classes");
    assert_eq!(
        package_module(&home_packages[1]),
        "GHC.Internal.Data.OldList"
    );
    assert_eq!(home_packages[1].imports().len(), 2);
    let transitive_home_rows = selected
        .acquired()
        .filter(|acquired| {
            matches!(acquired.code().body(), NativeCodeBody::Home(_))
                && package_children(acquired)
                    .iter()
                    .map(package_module)
                    .eq(["Tidepool.Internal.Resume", "Tidepool.Internal.Resume"])
        })
        .collect::<Vec<_>>();
    assert_eq!(
        transitive_home_rows.len(),
        1,
        "transitively reached HOME row retains package obligations"
    );
    let transitive_packages = package_children(&transitive_home_rows[0]);
    assert_eq!(transitive_packages.len(), 2);
    assert_ne!(
        transitive_packages[0].occurrence(),
        transitive_packages[1].occurrence(),
        "ordered slots retain two actual cohort occurrence choices"
    );
    let execution = first.items()[0]
        .native()
        .expect("package input item is executable")
        .clone();
    let operand = CompilerWorldCellOperand::from_checked_host_execution(
        &world,
        WorldCellOperandExposure::Input,
        1,
        &execution,
    )
    .expect("the package result is captured by the later-cell operand owner");
    let (prepared, admission) = settle(|| {
        let body = include_str!("../../tests/fixtures/world-native/PackageWorldConsumer.hs");
        let checked = prepare_checked(
            &endpoint,
            &world,
            &source,
            body,
            Some(operand),
            &[(51, "laterValue")],
        )?;
        assert_eq!(checked.stages().len(), 1);
        assert_eq!(checked.stages()[0].ordinals(), &[0]);
        prepare_world_cell_program(checked)
    });
    let later = prepared
        .seal(&admission)
        .expect("later World cell consumes the package-derived value");
    assert_eq!(later.items().len(), 1);
    let later_products = later.items()[0]
        .native_products()
        .expect("later item owns native products");
    assert!(
        later_products
            .linked_native_target()
            .expect("later item owns actual linked target")
            .imports()
            .iter()
            .all(|import| match import {
                LinkedNativeTargetImport::Code { acquired, .. }
                    if matches!(acquired.code().body(), NativeCodeBody::Package(_)) =>
                {
                    let module = package_module(acquired);
                    module != "GHC.Classes" && module != "GHC.Internal.Data.OldList"
                }
                _ => true,
            }),
        "the later cell consumes the issued value, not a package import chosen by name"
    );
}

#[test]
#[ignore = "requires the declared rooted compiler service; toolchain_package_occurrence_linkage_tests owns it"]
fn real_cached_home_world_item_admits_its_package_roots() {
    let producer = test_support::compiler_input_directory().unwrap();
    let sources = producer.path().join("sources");
    std::fs::create_dir(&sources).unwrap();
    std::fs::write(
        sources.join("CachedPackageWorldHome.hs"),
        include_str!("../../tests/fixtures/world-native/CachedPackageWorldHome.hs"),
    )
    .unwrap();
    let wrapper = sources.join("CachedPackageWorldEntry.hs");
    std::fs::write(
        &wrapper,
        include_str!("../../tests/fixtures/world-native/CachedPackageWorldEntry.hs"),
    )
    .unwrap();
    let frozen = FrozenEntrySources::capture(&[sources], &wrapper).unwrap();
    let entry = test_support::prepare_frozen_production_entry(
        &frozen,
        producer.path(),
        &producer.path().join("entry"),
    )
    .expect("the cached HOME owner comes from the production entry compiler");
    let owner = crate::declaration_join::ExactModuleIdentity {
        unit: "main".into(),
        module: "CachedPackageWorldHome".into(),
    };
    let publication = entry
        .products()
        .published_source_original_selection(
            &frozen
                .source_revision(b"cached package World fixture")
                .unwrap(),
            &owner,
        )
        .expect("the actual output owns its published source selection");
    let primary = Arc::new(
        crate::declaration_context::ExactDeclarationContext::new(&[], &[], Vec::new())
            .unwrap()
            .with_published_source_originals(&publication)
            .unwrap(),
    );
    assert!(primary.source_scope().admits(&owner));
    let prepare = |endpoint: &AdmittedCompilerEndpoint,
                   world: &Arc<CompilerWorld>,
                   source: &WorldSourceSelection,
                   first: u64| {
        let template = include_str!("../../tests/fixtures/world-native/PackageCellTemplate.hs")
            .replace(
                "{{CELL_IMPORTS}}",
                "import qualified\n  CachedPackageWorldHome as Cached\n{{CELL_IMPORTS}}",
            );
        let checked = prepare_checked_with_template(
            endpoint,
            world,
            source,
            include_str!("../../tests/fixtures/world-native/CachedPackageWorldItem.hs").into(),
            None,
            &[(first, "cachedWorldValue"), (first + 1, "cachedZeroValue")],
            template,
        )?;
        assert_eq!(checked.stages().len(), 1);
        prepare_world_cell_program(checked)
    };
    let ((endpoint, world, source, prepared), admission) = settle(|| {
        let (endpoint, world, source) = open_empty_world_with_primary(Some(Arc::clone(&primary)))?;
        let prepared = prepare(&endpoint, &world, &source, 41)?;
        Ok((endpoint, world, source, prepared))
    });
    let issued = Arc::clone(&prepared.final_packages);
    let output = prepared
        .seal(&admission)
        .expect("the cached HOME World item reaches native END");
    // Retained HOME products stay inline. Their package relation can still
    // be reacquired under the later reservation's exact bindings.
    let observation = crate::host_work::HostWorkObservation::new();
    let (repeat, next) = settle(|| observation.scope(|| prepare(&endpoint, &world, &source, 43)));
    let counts = observation.snapshot();
    use crate::host_work::HostWorkCounter;
    assert!(counts.get(HostWorkCounter::WorldPackageRelationRowReuse) > 0);
    assert_eq!(
        counts.get(HostWorkCounter::WorldSupportReceiptModuleReuse),
        0
    );
    assert!(!issued.is_empty());
    assert_eq!(issued.len(), repeat.final_packages.len());
    assert!(issued
        .iter()
        .zip(repeat.final_packages.iter())
        .all(|(a, b)| Arc::ptr_eq(a, b)));
    repeat.seal(&next).expect("repeated cached HOME admission");
    crate::certified_products::assert_actual_world_original_package_refusals(&output);
    // The value prefix advances per item; template authority stays with each
    // frozen original output. Recapture through the production fused consumer
    // and compare with independently closed general composition.
    for item in output.items() {
        use crate::artifact_inventory::CompilerSourceSupport;
        use crate::declaration_context::{CapturedTemplateImports, PreparedValueSourceSupport};
        use crate::host_work::{HostWorkCounter, HostWorkObservation};
        let original = item
            .native_products()
            .unwrap()
            .original_execution_evidence()
            .unwrap();
        let context = item.compiler_context();
        assert!(!Arc::ptr_eq(context, original.context()));
        let value = item
            .native()
            .unwrap()
            .value_interface_certificate()
            .unwrap();
        assert!(
            value.template_imports().is_some(),
            "the real HOME template must exercise the fused arm"
        );
        assert!(context
            .artifact_view()
            .artifact_ids()
            .contains(&value.certified_interface().artifact_id()));
        assert!(!context
            .compiler_source_support()
            .acquired_native_closures()
            .is_empty());
        let prepared =
            PreparedValueSourceSupport::new(context.clone(), item.source_lexical()).unwrap();
        let capture = CapturedTemplateImports::capture_fixture(&original, [owner.clone()])
            .unwrap()
            .unwrap();
        let work = HostWorkObservation::new();
        let fused = work
            .scope(|| prepared.retain_output(value.certified_interface(), Some(capture)))
            .unwrap();
        assert_eq!(work.snapshot().get(HostWorkCounter::SupportClose), 1);
        assert_eq!(fused.template_imports.as_ref(), value.template_imports());
        let types = original
            .context()
            .compiler_source_support()
            .selected_interfaces()
            .unwrap()
            .support_for_owners(vec![owner.clone()])
            .unwrap();
        let availability = original
            .context()
            .compiler_source_support()
            .native_availability()
            .for_compiler_roles(types.compiler_roles(), original.context().artifact_view())
            .unwrap();
        let templates = types.retain_normalized_availability(&availability).unwrap();
        let value_surface = prepared
            .retain_output(value.certified_interface(), None)
            .unwrap();
        let reference = CompilerSourceSupport::merge_with_full_custody_oracle(
            &value_surface.compiler_support,
            &templates,
        )
        .unwrap();
        assert_eq!(
            fused.compiler_support.artifacts().capture_graph_selection(),
            reference.artifacts().capture_graph_selection()
        );
        assert_eq!(
            fused.compiler_support.native_fact_owner().commitment(),
            reference.native_fact_owner().commitment()
        );
        assert_eq!(
            fused.compiler_support.artifacts().capture_graph_selection(),
            value
                .compiler_source_support()
                .artifacts()
                .capture_graph_selection()
        );
    }
    let products = output.items()[0]
        .native_products()
        .expect("cached HOME item owns native products");
    let selected = products
        .linked_native_target()
        .expect("cached HOME owns actual linked target");
    let home_rows = selected.acquired().filter(|acquired| matches!(acquired.code().body(), NativeCodeBody::Home(body) if body.owner().module == "CachedPackageWorldHome")).collect::<Vec<_>>();
    assert!(
        !home_rows.is_empty(),
        "World target demands Original HOME code"
    );
    for acquired in &home_rows {
        let NativeCodeGrant::Home {
            binding, product, ..
        } = acquired.grant()
        else {
            panic!("actual HOME grant")
        };
        let offered = primary
            .compiler_source_support()
            .native_availability()
            .issued_row(binding.binding.artifact())
            .expect("selected group belongs to actual Original input");
        assert!(
            offered.exact_group_support(binding).is_some(),
            "target retains exact input group issuer"
        );
        let issued = products
            .target_native_inputs()
            .certified_groups()
            .get(binding)
            .expect("actual target certifier owns selected group");
        assert!(
            product.same_issuance(issued),
            "linked acquisition retains selected issuing product"
        );
    }
    let packages = home_rows
        .iter()
        .flat_map(package_children)
        .map(|acquired| package_module(&acquired).to_owned())
        .collect::<Vec<_>>();
    assert!(
        packages.iter().any(|module| module == "Data.Text.Internal"),
        "cached HOME retains Data.Text package roots: {packages:?}"
    );
    let source_products = products
        .native_source_products()
        .expect("cached item has current source products");
    assert!(
        !source_products.target_requirements().is_empty(),
        "the final source target retains its ordered cached HOME dependency slots"
    );
}

mod active_only {
    use super::*;

    #[test]
    #[ignore = "requires the declared rooted compiler service; toolchain_world_reference_history_test owns it"]
    fn real_world_reference_history_restores_same_owner_and_rejects_crossed_ready() {
        use crate::host_work::HostWorkCounter as Counter;
        assert_eq!(
            std::env::var("TIDEPOOL_RETAINED_ORIGINAL_INPUT_BYTES").as_deref(),
            Ok("0")
        );
        let observation = crate::host_work::HostWorkObservation::new();
        observation.scope(|| {
            let ((endpoint, world, _), _) = settle(open_empty_world);
            let initial = observation.snapshot();
            assert_eq!(initial.get(Counter::WorldEnsureResidentProbe), 0);
            assert_eq!(initial.get(Counter::WorldEnsureComplete), 1);
            assert!(matches!(world.last_admission_residency().unwrap(), Some(tidepool_extract_cmd::WorldResidency::ActiveOnly(_))));
            let logical_world = *world.logical_id();
            // The active-only acquisition ended. Planning must not probe
            // or restore its World even when a physical miss is certain.
            let (plan, _) = settle(|| {
                crate::compiler_world::plan_cell(
                    &endpoint,
                    &world,
                    Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                        source: "let answer = 42".into(),
                        environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into()),
                    }),
                    None,
                )
            });
            assert!(Arc::ptr_eq(&plan.world_owned(), &world));
            assert_eq!(plan.items()[0].binders(), &["answer"]);
            let planned = observation.snapshot();
            for counter in [
                Counter::WorldEnsureResidentProbe,
                Counter::WorldEnsureNeedsAcquisition,
                Counter::WorldEnsureComplete,
            ] {
                assert_eq!(planned.get(counter), initial.get(counter), "{counter:?}");
            }
            for _ in 0..2 {
                let before = observation.snapshot();
                settle(|| {
                    let answer = crate::compiler_world::query_public_module(&endpoint, &world,
                        crate::compiler_world::PublicModuleQuestion::structured_type(
                            "Data.List".into(), tidepool_extract_cmd::InspectionNamespace::Value, "map".into()))?;
                    assert!(Arc::ptr_eq(answer.world(), &world));
                    assert!(matches!(answer.answer(), crate::compiler_world::WorldAnswer::Type { .. }), "actual query answer: {:?}", answer.answer());
                    Ok(())
                });
                let after = observation.snapshot();
                assert_eq!(after.get(Counter::WorldEnsureResidentProbe), before.get(Counter::WorldEnsureResidentProbe) + 1);
                assert_eq!(after.get(Counter::WorldEnsureNeedsAcquisition), before.get(Counter::WorldEnsureNeedsAcquisition) + 1);
                assert_eq!(after.get(Counter::WorldEnsureComplete), before.get(Counter::WorldEnsureComplete) + 1);
                assert_eq!(world.logical_id(), &logical_world);
                assert!(matches!(world.last_admission_residency().unwrap(), Some(tidepool_extract_cmd::WorldResidency::ActiveOnly(_))));
            }
            let crossed = settle_compiler_transaction_cancellable(
                CompilerTransactionCancellation::new(), |_| {},
                || crate::compiler_world::assert_actual_world_reference_pairing(&world, endpoint.identity()));
            assert!(crossed.action().is_ok(), "actual response mutation control: {:?}", crossed.action());
            assert!(matches!(crossed.close(), CompilerTransactionClose::Retired(evidence)
                if evidence.reason == tidepool_extract_cmd::CompilerTransactionCloseReason::FailedRequest),
                "crossed response must poison its actual transaction: {:?}", crossed.close());
        });
    }
}

#[test]
#[ignore = "requires the declared rooted compiler service; toolchain_host_type_backing_test owns it"]
fn real_host_json_interfaces_reuse_prepared_type_backing_and_compile_a_consumer() {
    let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs")
        .replace("DataKinds, QuasiQuotes", "DataKinds, QuasiQuotes, OverloadedStrings").replace(
        "{{CELL_IMPORTS}}",
        "import Tidepool.Aeson (object, (.=), toJSON)\nimport qualified Tidepool.Aeson as TidepoolHostJson\n{{CELL_IMPORTS}}",
    );
    let ((endpoint, world, source, prepared), admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            b"module Module where\n",
            Some(capture_declared_scaffold_sources()?),
        )?;
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            include_str!("../../tests/fixtures/world-native/HostJsonAnchor.hs").into(),
            None,
            &[(901, "original")],
            template.clone(),
        )?;
        Ok((
            endpoint,
            world,
            source,
            prepare_world_cell_program(checked)?,
        ))
    });
    let original = prepared.seal(&admission).unwrap();
    let prototype = crate::checked_cell::ExactHostBindingPrototype::from_checked(
        original.items()[0].native().unwrap(),
    )
    .unwrap();
    assert_observation_type_retirement(&world, None, &prototype);
    let directory = test_support::compiler_input_directory().unwrap();
    let warmed = prototype
        .type_interfaces()
        .prepare_compilation(directory.path(), endpoint.identity().producer_bytes())
        .unwrap();
    let paths = |artifacts: &[crate::declaration_join::DeclarationArtifact]| {
        artifacts
            .iter()
            .map(|artifact| {
                (
                    (
                        artifact.interface.unit.clone(),
                        artifact.interface.module.clone(),
                    ),
                    artifact.interface.path.clone(),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let sender_paths = paths(&warmed.artifacts);
    assert!(
        sender_paths.len() >= 2,
        "the actual JsonValue prototype has nonempty HOME TYPE dependencies"
    );

    // Reopen the issuer's real TYPE graph to give the other World equal
    // bindings with independent physical custody, without checking a second
    // fixture or introducing another compiler producer.
    let restored = {
        let root = test_support::compiler_input_directory().unwrap();
        let context = crate::declaration_context::ExactDeclarationContext::empty()
            .extend_type_interfaces(prototype.type_interfaces())
            .unwrap();
        let references = context.materialize_module_interfaces(root.path()).unwrap();
        let graph = context.artifact_view();
        let selection = graph.capture_graph_selection();
        let acquired = crate::declaration_context::RecoveredArtifactInventory::capture_bound(
            root.path(),
            &[],
            &references,
            &[],
            &[],
            &graph.descriptors(),
            &selection.bindings,
            &graph.binding_dependencies(),
        )
        .unwrap();
        let recipient = acquired
            .context_with_graph_selection(
                &selection,
                &context.compiler_input_projection().roles(),
                vec![],
                &mut PackageInterfaceValidation::default(),
            )
            .unwrap();
        Arc::new(
            recipient
                .select_original_type_interfaces(&[], &[prototype.signature()])
                .unwrap(),
        )
    };
    assert!(restored.same_authenticated_interfaces(prototype.type_interfaces()));
    let recipient_directory = test_support::compiler_input_directory().unwrap();
    let reopened = restored
        .prepare_compilation(
            recipient_directory.path(),
            endpoint.identity().producer_bytes(),
        )
        .unwrap();
    let receiver_paths = paths(&reopened.artifacts);
    assert_ne!(
        receiver_paths, sender_paths,
        "the two acquisitions must be distinguishable"
    );
    let recipient = world.with_imported_type_interfaces(&[restored]).unwrap();
    let recipient = assert_observation_type_retirement(
        &recipient,
        Some(recipient.host_binding_context()),
        &prototype,
    )
    .prepare_host_types(std::slice::from_ref(&prototype))
    .unwrap();

    let mut interfaces = Vec::new();
    let prepared = world
        .prepare_host_types(std::slice::from_ref(&prototype))
        .unwrap();
    let independent = crate::checked_cell::ExactHostBindingPrototype::from_checked(
        original.items()[0].native().unwrap(),
    )
    .unwrap();
    assert_eq!(independent.digest(), prototype.digest());
    assert!(
        prepared.get(&independent).is_none(),
        "a fresh prototype needs its own preparation"
    );
    drop(independent);
    for (generation, binding, incoming, expected) in [
        (902, "hostFirst", &prepared, &sender_paths),
        (903, "hostSecond", &recipient, &receiver_paths),
    ] {
        let request = incoming
            .get(&prototype)
            .unwrap()
            .clone()
            .interface_request(
                [29; 32],
                tidepool_repr::Generation(generation),
                binding.to_owned(),
            )
            .unwrap();
        let offer = request
            .prepare_interface_offer(endpoint.identity().producer_bytes())
            .unwrap();
        assert_eq!(
            &paths(&offer.compilation.artifacts),
            expected,
            "GHC receives the recipient's TYPE inputs"
        );
        drop(offer);
        let (interface, _) = settle(|| issue_host_binding_interface(&request, &mut |_| {}));
        assert!(interface.issued_for(&request));
        assert!(Arc::ptr_eq(interface.prototype(), &prototype));
        let value = interface.value_interface_certificate();
        assert_eq!(value.type_product().dependencies().len(), expected.len());
        for dependency in value.type_product().dependencies().values() {
            let owner = &dependency.entry().descriptor.owner;
            let physical = dependency
                .parts()
                .unwrap()
                .into_iter()
                .find(|part| {
                    part.kind
                        == crate::declaration_context::original_inputs::OriginalInputKind::Interface
                })
                .unwrap();
            assert_eq!(
                &physical.path,
                &expected[&(owner.unit.clone(), owner.module.clone())],
                "the sealed value retains the exact physical TYPE input offered to GHC"
            );
        }
        interfaces.push(interface);
    }
    assert_ne!(
        interfaces[0]
            .value_interface_certificate()
            .type_product()
            .leaf_binding(),
        interfaces[1]
            .value_interface_certificate()
            .type_product()
            .leaf_binding()
    );
    drop(warmed);
    drop(prepared);
    drop(reopened);
    drop(recipient);
    drop(original);
    drop(prototype);
    let interface = interfaces.remove(0);
    let second_interface = interfaces.remove(0);
    let owner = interface.value_interface_certificate().owner();
    let symbol = tidepool_repr::execution_schema::SymbolIdentity {
        unit: "main".into(),
        module: owner.module_name(),
        namespace: "value".into(),
        occurrence: "hostFirst".into(),
        record_parent: None,
    };
    let session_var = tidepool_repr::SessionVarId::from_extract(
        tidepool_codegen::prepared_program::session_var_id(&owner.module_name(), "hostFirst"),
    );
    let second_owner = second_interface.value_interface_certificate().owner();
    let second_symbol = tidepool_repr::execution_schema::SymbolIdentity {
        unit: "main".into(),
        module: second_owner.module_name(),
        namespace: "value".into(),
        occurrence: "hostSecond".into(),
        record_parent: None,
    };
    let second_var = tidepool_repr::SessionVarId::from_extract(
        tidepool_codegen::prepared_program::session_var_id(
            &second_owner.module_name(),
            "hostSecond",
        ),
    );
    let (prepared, admission) = settle(|| {
        let visible = world.with_visible_host_bindings(
            0,
            [
                crate::compiler_world::CompilerWorldHostBinding::from_host_interface(
                    "hostFirst",
                    &symbol,
                    session_var,
                    1,
                    interface.clone(),
                ),
                crate::compiler_world::CompilerWorldHostBinding::from_host_interface(
                    "hostSecond",
                    &second_symbol,
                    second_var,
                    1,
                    second_interface.clone(),
                ),
            ],
        )?;
        let released =
            assert_observation_type_retirement(visible.world(), None, interface.prototype());
        let checked = prepare_checked_with_template(
            &endpoint,
            &released,
            &source,
            "let observed = TidepoolHostJson.Array [hostFirst, hostSecond]".into(),
            None,
            &[(904, "observed")],
            template,
        )?;
        prepare_world_cell_program(checked)
    });
    let consumer = prepared.seal(&admission).unwrap();
    assert_eq!(consumer.items().len(), 1);
    assert!(consumer.items()[0].native().is_some());
}

/// The same TYPE owners can also occur in live checked values. Their separate
/// witnesses must survive even when the primary no longer selects those owners.
fn assert_observation_type_retirement(
    world: &Arc<CompilerWorld>,
    scope: Option<&crate::declaration_context::ExactDeclarationContext>,
    prototype: &Arc<crate::checked_cell::ExactHostBindingPrototype>,
) -> Arc<CompilerWorld> {
    use crate::compiler_world::{WorldObservationProfile, WorldObservationScaffold};
    let scaffold = |fragment: &'static str, input| {
        Arc::new(
            WorldObservationScaffold::new(
                WorldObservationProfile::Workbench,
                Arc::from(fragment),
                Vec::new(),
                None,
                input,
            )
            .unwrap(),
        )
    };
    let observation = scaffold(
        "sessionInput :: TidepoolActivationInput\nsessionInput = undefined\n",
        Some(prototype.clone()),
    );
    let observed = world
        .with_observation_scaffold(scope, Some(observation.clone()))
        .unwrap();
    assert!(!observed.host_binding_context().compiler_roles().is_empty());
    assert!(Arc::ptr_eq(
        &observed,
        &observed
            .with_observation_scaffold(scope, Some(observation))
            .unwrap()
    ));
    // Ordinary cells still supply a scaffold after the request has ended.
    let ordinary = scaffold("ordinaryObservation = ()", None);
    let fresh = world
        .with_observation_scaffold(scope, Some(ordinary.clone()))
        .unwrap();
    let replaced = observed
        .with_observation_scaffold(scope, Some(ordinary))
        .unwrap();
    assert_eq!(replaced.logical_id(), fresh.logical_id());
    let released = observed.with_observation_scaffold(scope, None).unwrap();
    assert!(released
        .host_binding_context()
        .same_authenticated_context(world.host_binding_context()));
    assert_eq!(
        released.logical_id(),
        world.logical_id(),
        "retiring a private annotation must restore the original cold primary"
    );
    released
}

fn checked_value_successor(
    world: &Arc<CompilerWorld>,
    program: &Arc<crate::checked_cell::CellProgram>,
    index: usize,
    row: Arc<crate::checked_cell::CheckedValueArtifact>,
) -> Arc<CompilerWorld> {
    let binder = &program
        .world_program()
        .item(index)
        .expect("actual World item")
        .binders()[0];
    let symbol = tidepool_repr::execution_schema::SymbolIdentity {
        unit: "main".into(),
        module: binder.module().into(),
        namespace: "value".into(),
        occurrence: binder.name().into(),
        record_parent: None,
    };
    program
        .item_successor(
            world,
            program.items()[index].checked_item(),
            [
                crate::compiler_world::CompilerWorldBinding::from_checked_value(
                    binder.name(),
                    &symbol,
                    tidepool_repr::SessionVarId::from_extract(binder.varid()),
                    0,
                    row,
                ),
            ],
        )
        .expect("actual completed World item successor")
        .world()
        .clone()
}

fn assert_first_demand_closure(products: &SealedTurnProducts) {
    use crate::linked_native::NativeOccurrenceId;

    let target = products.linked_native_target().unwrap();
    // Start with the code an entry can actually call. The linker starts with
    // the whole selected HOME set, which would hide a spurious selection here.
    let mut pending = Vec::from_iter(target.entry_occurrence());
    for import in target.imports() {
        if let LinkedNativeTargetImport::Code { acquired, .. } = import {
            pending.push(acquired.occurrence());
        }
    }
    let mut reached = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !reached.insert(id) {
            continue;
        }
        let node = target.get(id).expect("reachable code has an acquisition");
        for import in node.imports() {
            if let AcquiredNativeImport::Code { acquired, .. } = import {
                pending.push(acquired.occurrence());
            }
        }
    }
    assert_eq!(
        target
            .acquired()
            .map(|code| code.occurrence())
            .collect::<BTreeSet<_>>(),
        reached,
        "acquired code must be reachable from the entry or its imported slots"
    );

    // Held heads can also reach historical children. Check every scoped
    // selection without equating physical group counts and linked occurrences.
    let sources = products.native_source_products().unwrap();
    for row in sources.groups() {
        let id = NativeOccurrenceId::Home(row.binding());
        let code = target.get(id).expect("selected HOME binding is linked");
        let NativeCodeGrant::Home { product, .. } = code.grant() else {
            panic!("selected HOME binding has a HOME grant")
        };
        assert!(
            product.same_issuance(row.group()),
            "issuer changed for {id:?}"
        );
    }
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn fresh_support_slices_link_distinct_exports_across_world_successors() {
    use tidepool_repr::execution_schema::ModuleProductCoverage;

    // ZZZ sorts after the generated target, preventing the closed-prefix
    // encoding. Each cell must therefore admit selected rows inline.
    let body = include_str!("../../tests/fixtures/world-native/PriorSourceModule.hs").replacen(
        "module Module ",
        "module ZZZ ",
        1,
    );
    let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs")
        .replace("{{CELL_IMPORTS}}", "import qualified ZZZ\n{{CELL_IMPORTS}}");
    let ((endpoint, world, source), _) = settle(|| {
        open_world_with_named_module(
            None,
            "ZZZ.hs",
            body.as_bytes(),
            Some(capture_declared_scaffold_sources()?),
        )
    });
    let issue = |world: &Arc<CompilerWorld>,
                 generation,
                 name: &str,
                 expression: &str,
                 expected: &str| {
        let mut issued = None;
        let (prepared, admission) = settle(|| {
            let checked = prepare_checked_with_template(
                &endpoint,
                world,
                &source,
                format!("let {name} = {expression}"),
                None,
                &[(generation, name)],
                template.clone(),
            )?;
            let [stage] = checked.stages() else {
                panic!("one standalone executable")
            };
            let rows = stage.module_products().products();
            let support = rows.last().expect("support and generated target");
            assert_eq!(support.module, "ZZZ");
            assert_eq!(support.coverage(), ModuleProductCoverage::Selected);
            assert!(rows
                .iter()
                .any(|row| row.coverage() == ModuleProductCoverage::Complete));
            for export in ["plainNumber", "textNumber", "unusedNumber"] {
                assert_eq!(
                    support
                        .groups
                        .iter()
                        .flat_map(|group| group.binders())
                        .any(|binder| binder.occurrence == export),
                    export == expected,
                    "fresh support export {export} for {name}"
                );
            }
            prepare_world_cell_program_observing_home_contracts(checked, &mut |index, originals| {
                assert_eq!(index, 0);
                let product = originals
                    .current_products()
                    .iter()
                    .find(|product| product.owner().module == "ZZZ")
                    .expect("new support issuance");
                assert!(!product.original_native().is_complete());
                assert!(issued.replace(product.clone()).is_none());
            })
        });
        let program = prepared
            .seal(&admission)
            .expect("standalone executable END");
        let issued = issued.expect("standalone support product");
        let products = program.items()[0].native_products().unwrap();
        assert_first_demand_closure(products);
        let target = products.linked_native_target().unwrap();
        assert!(
            target.acquired().any(|acquired| {
                let NativeCodeBody::Home(body) = acquired.code().body() else {
                    return false;
                };
                let NativeCodeGrant::Home { product, .. } = acquired.grant() else {
                    return false;
                };
                body.owner().module == "ZZZ"
                    && body
                        .exported_values()
                        .any(|(binder, _)| binder.occurrence == expected)
                    && certified_products::authenticates_original_native_group(
                        &issued,
                        body.original_ordinal(),
                        product,
                    )
            }),
            "linked {expected} must come from this cell's actual issuance"
        );
        (program, issued)
    };
    let (first, a) = issue(
        &world,
        91,
        "firstResult",
        "ZZZ.plainNumber 7",
        "plainNumber",
    );
    let row = first.items()[0]
        .native()
        .unwrap()
        .value_interface_certificate()
        .unwrap();
    let successor = checked_value_successor(&world, &first, 0, row);
    let (_, b) = issue(
        &successor,
        92,
        "secondResult",
        r#"ZZZ.textNumber "two""#,
        "textNumber",
    );
    assert_eq!(a.interface_bytes(), b.interface_bytes());
    assert_ne!(a.product_bytes(), b.product_bytes());

    // One typed stage shares the two support groups. The first target has
    // no Text dependency and neither target needs the third export.
    let bindings = "let leftNumber = ZZZ.plainNumber 7\nlet rightNumber = ZZZ.textNumber \"two\"";
    let check_support = |stage: &crate::compiler_world::CheckedWorldCellStage| {
        let support = stage
            .module_products()
            .products()
            .iter()
            .find(|row| row.module == "ZZZ")
            .unwrap();
        assert_eq!(support.coverage(), ModuleProductCoverage::Selected);
        let exports = support
            .groups
            .iter()
            .flat_map(|group| group.binders())
            .map(|binder| binder.occurrence.as_str())
            .collect::<BTreeSet<_>>();
        assert!(exports.contains("plainNumber") && exports.contains("textNumber"));
        assert!(!exports.contains("unusedNumber"));
    };
    let (prepared, admission) = settle(|| {
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            bindings.into(),
            None,
            &[(93, "leftNumber"), (94, "rightNumber")],
            template.clone(),
        )?;
        let [stage] = checked.stages() else {
            panic!("one executable stage for both bindings")
        };
        assert_eq!(stage.ordinals(), &[0, 1]);
        check_support(stage);
        prepare_world_cell_program(checked)
    });
    let paired = prepared
        .seal(&admission)
        .expect("both executable items seal");
    let check_targets = |program: &crate::checked_cell::CellProgram, first: usize| {
        for (index, expected) in ["plainNumber", "textNumber"].into_iter().enumerate() {
            let item = &program.items()[first + index];
            let products = item.native_products().unwrap();
            assert_first_demand_closure(products);
            let target = products.linked_native_target().unwrap();
            let mut seen = BTreeSet::new();
            let mut packages = 0;
            for acquired in target.acquired() {
                let NativeCodeBody::Home(home) = acquired.code().body() else {
                    continue;
                };
                if home.owner().module != "ZZZ" {
                    continue;
                }
                packages += package_children(&acquired).len();
                for (symbol, _) in home.exported_values() {
                    if matches!(
                        symbol.occurrence.as_str(),
                        "plainNumber" | "textNumber" | "unusedNumber"
                    ) {
                        seen.insert(symbol.occurrence.clone());
                    }
                }
            }
            assert_eq!(seen, BTreeSet::from([expected.to_owned()]));
            assert_eq!(packages > 0, expected == "textNumber");
        }
    };
    check_targets(&paired, 0);
    let mut next = Arc::clone(&world);
    for (index, item) in paired.items().iter().enumerate() {
        let row = item
            .native()
            .unwrap()
            .value_interface_certificate()
            .unwrap();
        next = checked_value_successor(&next, &paired, index, row);
    }
    let (_, later) = issue(
        &next,
        95,
        "laterResult",
        "ZZZ.unusedNumber (leftNumber + rightNumber)",
        "unusedNumber",
    );
    assert_eq!(later.interface_bytes(), a.interface_bytes());

    // Both lexical prefixes lend their canonical source to the same executable stage.
    use crate::cell_plan::WorldCellReservationRequest as Request;
    for (prefix, slot, template) in [
        (
            "import qualified ZZZ",
            Request::Prologue { declaration: 96 },
            include_str!("../../tests/fixtures/world-native/CellTemplate.hs").to_owned(),
        ),
        (
            "data Boundary = Boundary",
            Request::Declaration { declaration: 96 },
            template.clone(),
        ),
    ] {
        let (prepared, admission) = settle(|| {
            let plan = crate::compiler_world::plan_cell(
                &endpoint,
                &world,
                Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                    source: format!("{prefix}\n{bindings}"),
                    environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
                }),
                None,
            )?;
            let checked = admit_checked_plan(
                &endpoint,
                &plan,
                &source,
                Some(slot),
                &[(97, "leftNumber"), (98, "rightNumber")],
            )?;
            let [prior, stage] = checked.stages() else {
                panic!("one prefix followed by the paired demands")
            };
            assert_eq!(prior.ordinals(), &[0]);
            assert_eq!(stage.ordinals(), &[1, 2]);
            check_support(stage);
            let receiver = certified_products::FinalizationSource::world(&checked, stage).unwrap();
            receiver
                .validate_selected_support_stage(stage.module_products())
                .unwrap();
            assert!(receiver
                .validate_selected_support_stage(prior.module_products())
                .is_err());
            assert!(
                certified_products::FinalizationSource::world(&checked, prior)
                    .unwrap()
                    .validate_selected_support_stage(stage.module_products())
                    .is_err()
            );
            let mut canonical = None;
            prepare_world_cell_program_observing_home_contracts(checked, &mut |index, originals| {
                if index == 0 {
                    canonical =
                        originals.artifact_entries().iter().find_map(|entry| {
                            match &entry.payload {
                                crate::artifact_inventory::ArtifactPayload::Canonical(
                                    interface,
                                ) if interface.module() == "ZZZ" => Some(interface.clone()),
                                _ => None,
                            }
                        });
                    assert!(canonical.as_ref().unwrap().can_prepare_original_from_core());
                } else {
                    let receipt = originals
                        .receipt()
                        .modules
                        .iter()
                        .find(|row| row.module == "ZZZ")
                        .unwrap();
                    assert_eq!(
                        receipt.origin,
                        certified_products::ProductOrigin::RetainedCore
                    );
                    let issued = originals
                        .current_products()
                        .iter()
                        .find(|product| product.owner().module == "ZZZ")
                        .unwrap();
                    assert_eq!(Some(issued.module_interface()), canonical.as_ref());
                    assert!(!issued.original_native().is_complete());
                }
            })
        });
        let program = prepared
            .seal(&admission)
            .expect("prefix and two executable items");
        check_targets(&program, 1);
    }
}

fn prior_source_owner() -> crate::declaration_join::ExactModuleIdentity {
    crate::declaration_join::ExactModuleIdentity {
        unit: "main".into(),
        module: "Module".into(),
    }
}

fn module_cell_template() -> String {
    include_str!("../../tests/fixtures/world-native/CellTemplate.hs").replace(
        "{{CELL_IMPORTS}}",
        "import qualified Module\n{{CELL_IMPORTS}}",
    )
}

fn direct_module_primary(
    first_body: &str,
) -> Arc<crate::declaration_context::ExactDeclarationContext> {
    let owner = prior_source_owner();
    let module = include_bytes!("../../tests/fixtures/world-native/PriorSourceModule.hs");
    // A user import supplies lexical scope. The separate template request
    // supplies partial native code. Neither fact implies the other.
    let (prepared, admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            module,
            Some(capture_declared_scaffold_sources()?),
        )?;
        let plan = crate::compiler_world::plan_cell(
            &endpoint,
            &world,
            Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                source: "import qualified Module".into(),
                environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(
                    include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into(),
                ),
            }),
            None,
        )?;
        let checked = admit_checked_plan(
            &endpoint,
            &plan,
            &source,
            Some(crate::cell_plan::WorldCellReservationRequest::Prologue { declaration: 150 }),
            &[],
        )?;
        prepare_world_cell_program(checked)
    });
    let first = prepared.seal(&admission).unwrap();
    let lexical = first.items()[0].compiler_context();
    assert!(lexical.source_scope().admits(&owner));
    let (prepared, admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            module,
            Some(capture_declared_scaffold_sources()?),
        )?;
        let checked = prepare_checked_with_template(
            &endpoint,
            &world,
            &source,
            first_body.into(),
            None,
            &[(153, "firstResult")],
            module_cell_template(),
        )?;
        prepare_world_cell_program(checked)
    });
    let imported = prepared.seal(&admission).unwrap();
    let initial = imported.items()[0].native_products().unwrap();
    let original_context = initial.original_execution_context().unwrap();
    assert!(!original_context.source_scope().admits(&owner));
    assert!(lexical
        .compiler_roles()
        .original_selection(&owner)
        .is_none());
    let direct_support = original_context
        .compiler_source_support()
        .source_support(&BTreeSet::from([owner.clone()]))
        .unwrap();
    let primary = Arc::new(
        lexical
            .as_ref()
            .clone()
            .extend_issued_compiler_support(&direct_support)
            .unwrap(),
    );
    assert!(primary.source_scope().admits(&owner));
    primary
}

fn module_bindings(
    products: &SealedTurnProducts,
) -> BTreeMap<String, crate::artifact_inventory::NativeGroupBinding> {
    let mut grants = BTreeMap::new();
    for (binding, acquired) in products.linked_native_target().unwrap().acquired_homes() {
        let NativeCodeBody::Home(body) = acquired.code().body() else {
            unreachable!()
        };
        if body.owner().module != "Module" {
            continue;
        }
        for (symbol, _) in body.exported_values() {
            if matches!(
                symbol.occurrence.as_str(),
                "plainNumber" | "textNumber" | "unusedNumber"
            ) {
                assert!(grants.insert(symbol.occurrence.clone(), binding).is_none());
            }
        }
    }
    grants
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn direct_partial_original_and_new_retained_group_link_in_one_target() {
    let owner = prior_source_owner();
    let module = include_bytes!("../../tests/fixtures/world-native/PriorSourceModule.hs");
    let template = module_cell_template();
    let primary = direct_module_primary("let firstResult = Module.plainNumber 7");
    let (direct, original) = primary
        .compiler_roles()
        .original_selection(&owner)
        .expect("the first request must provide a direct Original");
    let crate::artifact_inventory::ArtifactPayload::Original(product) = &original.payload else {
        unreachable!()
    };
    assert_eq!(direct.artifact, product.artifact_id());
    assert!(!product.original_native().is_complete());
    let has = |product: &crate::recovery_artifacts::CertifiedRecoveryProduct, name: &str| {
        product
            .original_native()
            .group_binders()
            .flat_map(|(_, symbols)| symbols)
            .any(|symbol| symbol.occurrence == name)
    };
    assert!(has(product, "plainNumber"));
    assert!(!has(product, "textNumber"));
    let run = |primary: &Arc<crate::declaration_context::ExactDeclarationContext>,
               file: &str,
               generation: u64| {
        let mut issued = None;
        let (prepared, admission) = settle(|| {
            let (endpoint, world, source) = open_world_with_named_module(
                Some(primary.clone()),
                file,
                if file == "Module.hs" {
                    module
                } else {
                    b"module Other where\n"
                },
                Some(capture_declared_scaffold_sources()?),
            )?;
            let checked = prepare_checked_with_template(
                &endpoint,
                &world,
                &source,
                r#"let combined = Module.plainNumber (Module.textNumber "two")"#.into(),
                None,
                &[(generation, "combined")],
                template.clone(),
            )?;
            assert_eq!(
                checked
                    .primary_context()
                    .compiler_roles()
                    .original_selection(&owner)
                    .unwrap()
                    .0,
                direct
            );

            let [stage] = checked.stages() else {
                panic!("one mixed stage")
            };
            let support = stage
                .module_products()
                .products()
                .iter()
                .find(|row| row.module == "Module")
                .expect("new group delivered under the direct source");
            assert_eq!(
                support.coverage(),
                tidepool_repr::execution_schema::ModuleProductCoverage::Selected
            );
            let delivered = support
                .groups
                .iter()
                .flat_map(|group| group.binders())
                .map(|symbol| symbol.occurrence.as_str())
                .collect::<BTreeSet<_>>();
            assert!(delivered.contains("textNumber"));
            assert!(!delivered.contains("plainNumber") && !delivered.contains("unusedNumber"));
            prepare_world_cell_program_observing_home_contracts(checked, &mut |_, originals| {
                let receipt = originals
                    .receipt()
                    .modules
                    .iter()
                    .find(|row| row.module == "Module")
                    .unwrap();
                assert_eq!(
                    receipt.origin,
                    certified_products::ProductOrigin::RetainedCore
                );
                let next = originals.current_products().get("main", "Module").unwrap();
                assert_eq!(product.module_interface(), next.module_interface());
                assert!(!next.original_native().is_complete());
                assert!(issued.replace(next.clone()).is_none());
            })
        });
        let combined = prepared.seal(&admission).unwrap();
        let issued = issued.unwrap();
        assert_ne!(issued.artifact_id(), product.artifact_id());
        let products = combined.items()[0].native_products().unwrap();
        assert_first_demand_closure(products);
        let grants = module_bindings(products)
            .into_iter()
            .map(|(name, binding)| (name, binding.binding.artifact()))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            grants,
            BTreeMap::from([
                ("plainNumber".to_owned(), product.artifact_id()),
                ("textNumber".to_owned(), issued.artifact_id()),
            ])
        );
        let retained = products.original_execution_context().unwrap();
        assert_eq!(
            retained
                .compiler_roles()
                .original_selection(&owner)
                .unwrap()
                .0,
            direct
        );
        assert!(product.is_retained_by(retained.artifact_view()));
        assert!(issued.is_retained_by(retained.artifact_view()));
        let continuation = Arc::clone(combined.items()[0].compiler_context());
        let value = combined.items()[0]
            .native()
            .unwrap()
            .value_interface_certificate()
            .unwrap()
            .certified_interface()
            .clone();
        // Value admission also assembles a narrower compiler namespace.
        // Re-adding this exact checked value must not select its private
        // supplemental carrier as a second direct Original.
        assert!(retained
            .compiler_source_support()
            .native_offers()
            .iter()
            .any(|offer| offer.original() == issued.artifact_id()));
        for view in [
            retained.compiler_source_support(),
            continuation.compiler_source_support(),
        ] {
            let reduced = view
                .without_value_roots(&BTreeSet::from([value.artifact_id()]))
                .unwrap()
                .retain_custody(continuation.artifact_view())
                .unwrap();
            assert!(reduced
                .artifacts()
                .artifact_ids()
                .contains(&value.artifact_id()));
            let reissued = reduced
                .admit_value_interfaces(std::slice::from_ref(&value))
                .unwrap();
            assert_eq!(
                reissued
                    .compiler_roles()
                    .original_selection(&owner)
                    .unwrap()
                    .0,
                direct
            );
        }
        (retained, issued, continuation)
    };
    let (_, physical, _) = run(&primary, "Module.hs", 154);
    let (retained, issued, published) = run(&primary, "Other.hs", 155);
    assert_eq!(physical.artifact_id(), issued.artifact_id());
    let scratch = test_support::compiler_input_directory().unwrap();
    let restored = Arc::new(test_support::restore_context(
        &retained,
        &scratch.path().join("recovery"),
    ));
    assert_eq!(retained.semantic_sha256(), restored.semantic_sha256());
    assert_eq!(
        restored
            .compiler_roles()
            .original_selection(&owner)
            .unwrap()
            .0,
        direct
    );
    assert!(product.is_retained_by(restored.artifact_view()));
    assert!(issued.is_retained_by(restored.artifact_view()));
    for (ctx, generation) in [(&restored, 156), (&retained, 157), (&published, 158)] {
        let (_, repeated, _) = run(ctx, "Other.hs", generation);
        assert_eq!(issued.artifact_id(), repeated.artifact_id());
    }
}

fn admit_prior_source_demands(
    endpoint: &AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    source: WorldSourceSelection,
) -> Result<Arc<CheckedWorldCellProgram>, CompileError> {
    let template = test_support::bind_cell_template().replace(
        "{{CELL_IMPORTS}}",
        "import qualified Module\n{{CELL_IMPORTS}}",
    );
    let plan = crate::compiler_world::plan_cell(
        endpoint,
        world,
        Arc::new(tidepool_extract_cmd::WorldCellRecipe {
            source: include_str!("../../tests/fixtures/world-native/PriorSourceFirstDemands.hs")
                .into(),
            environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
        }),
        None,
    )?;
    assert_eq!(plan.items().len(), 7);
    let origin = CompilerTransactionOrigin::current().unwrap();
    let subject = WorldCellAdmissionSubject::for_source_transaction(
        &origin,
        [19; 16],
        0,
        1,
        1,
        [b"prior Source first-demand control".to_vec()],
    )?;
    use crate::cell_plan::WorldCellReservationRequest as Request;
    let bind = |generation, name: &str| Request::Bind {
        value: generation,
        bindings: vec![(
            name.to_owned(),
            tidepool_repr::SessionVarId::from_extract(
                tidepool_codegen::prepared_program::session_var_id(
                    &tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation))
                        .module_name(),
                    name,
                ),
            ),
        )],
    };
    let reservation = plan.reserve(plan.issue_admission_token(
        subject,
        vec![
            bind(71, "priorSeed"),
            Request::Declaration { declaration: 72 },
            bind(73, "priorPlain"),
            bind(74, "priorSibling"),
            Request::Declaration { declaration: 75 },
            bind(76, "priorText"),
            bind(77, "priorAgain"),
        ],
    )?)?;
    let checked = crate::compiler_world::admit_world_cell_program(
        endpoint,
        reservation,
        source.clone(),
        source,
        &origin,
    )?
    .map_err(|refusal| {
        CompileError::ExtractFailed(format!("prior Source World producer refused: {refusal:?}"))
    })?;
    assert_eq!(checked.stages().len(), 5);
    Ok(checked)
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn direct_partial_original_keeps_both_supplements_private_across_stages() {
    // Pin the sibling of the first demanded group. Each executable pair must
    // now use one new delivery and one group from a different issuer.
    let owner = prior_source_owner();
    let primary = direct_module_primary("let firstResult = Module.unusedNumber 7");
    let (direct, entry) = primary.compiler_roles().original_selection(&owner).unwrap();
    let crate::artifact_inventory::ArtifactPayload::Original(initial) = &entry.payload else {
        unreachable!()
    };
    assert!(!initial.original_native().is_complete());
    let mut deliveries = BTreeMap::new();
    let (prepared, admission) = settle(|| {
        let (endpoint, world, source) = open_world_with_named_module(
            Some(Arc::clone(&primary)),
            "Other.hs",
            b"module Other where\n",
            Some(capture_declared_scaffold_sources()?),
        )?;
        let checked = admit_prior_source_demands(&endpoint, &world, source)?;
        prepare_world_cell_program_observing_home_contracts(checked, &mut |stage, originals| {
            let receipt = originals
                .receipt()
                .modules
                .iter()
                .find(|row| row.module == "Module");
            if !matches!(stage, 2 | 4) {
                assert!(receipt.is_none(), "unexpected Module issuance at {stage}");
                return;
            }
            assert_eq!(
                receipt.unwrap().origin,
                certified_products::ProductOrigin::RetainedCore
            );
            let product = originals.current_products().get("main", "Module").unwrap();
            assert_eq!(product.module_interface(), initial.module_interface());
            assert!(!product.original_native().is_complete());
            assert!(deliveries.insert(stage, product.clone()).is_none());
        })
    });
    let program = prepared.seal(&admission).unwrap();
    let plain = &deliveries[&2];
    let text = &deliveries[&4];
    let mut ordinals = BTreeSet::new();
    for product in [initial, plain, text] {
        let groups = product.original_native().group_binders();
        assert!(groups.len() > 0);
        for (ordinal, _) in groups {
            assert!(
                ordinals.insert(ordinal),
                "redelivered Module group {ordinal}"
            );
        }
    }
    let demand = |index: usize,
                  name: &str,
                  expected: &crate::recovery_artifacts::CertifiedRecoveryProduct| {
        let products = program.items()[index].native_products().unwrap();
        assert_first_demand_closure(products);
        let grants = module_bindings(products);
        assert_eq!(grants.len(), 1, "item {index} acquired {grants:?}");
        let binding = grants[name];
        assert_eq!(binding.binding.artifact(), expected.artifact_id());
        binding
    };
    let first_plain = demand(2, "plainNumber", plain);
    demand(3, "unusedNumber", initial);
    demand(5, "textNumber", text);
    assert_eq!(demand(6, "plainNumber", plain), first_plain);

    let last = &program.items()[6];
    let retained = last
        .native_products()
        .unwrap()
        .original_execution_context()
        .unwrap();
    let value = last
        .native()
        .unwrap()
        .value_interface_certificate()
        .unwrap()
        .certified_interface()
        .clone();
    // The last target links the earlier delivery. Its executable custody
    // alone does not advertise that delivery to the compiler. Exercise both
    // it and the union of the two actual issuers' source projections.
    let supplemental_offers = |support: &crate::artifact_inventory::CompilerSourceSupport| {
        support
            .native_offers()
            .iter()
            .map(|offer| offer.original())
            .filter(|id| *id == plain.artifact_id() || *id == text.artifact_id())
            .collect::<BTreeSet<_>>()
    };
    assert!(!supplemental_offers(retained.compiler_source_support()).contains(&plain.artifact_id()));
    let mut joined = retained.as_ref().clone();
    for (index, supplement) in [(2, plain), (5, text)] {
        let stage = program.items()[index]
            .native_products()
            .unwrap()
            .original_execution_context()
            .unwrap();
        let support = stage
            .compiler_source_support()
            .source_support(&BTreeSet::from([owner.clone()]))
            .unwrap();
        assert!(
            supplemental_offers(&support).contains(&supplement.artifact_id()),
            "item {index} did not issue its supplement"
        );
        joined = joined.extend_issued_compiler_support(&support).unwrap();
    }
    assert_eq!(
        supplemental_offers(joined.compiler_source_support()),
        BTreeSet::from([plain.artifact_id(), text.artifact_id()])
    );

    let scratch = test_support::compiler_input_directory().unwrap();
    for (directory, live) in [("target", retained.as_ref()), ("combined", &joined)] {
        let restored = test_support::restore_context(live, &scratch.path().join(directory));
        assert_eq!(live.semantic_sha256(), restored.semantic_sha256());
        let offers = supplemental_offers(live.compiler_source_support());
        for context in [live, &restored] {
            assert_eq!(
                context
                    .compiler_roles()
                    .original_selection(&owner)
                    .unwrap()
                    .0,
                direct
            );
            for product in [initial, plain, text] {
                assert!(
                    product.is_retained_by(context.artifact_view()),
                    "missing delivery {:?}",
                    product.owner()
                );
            }
            let reduced = context
                .compiler_source_support()
                .without_value_roots(&BTreeSet::from([value.artifact_id()]))
                .unwrap()
                .retain_custody(last.compiler_context().artifact_view())
                .unwrap();
            assert!(reduced
                .artifacts()
                .artifact_ids()
                .contains(&value.artifact_id()));
            assert_eq!(supplemental_offers(&reduced), offers);
            let reissued = reduced
                .admit_value_interfaces(std::slice::from_ref(&value))
                .unwrap();
            assert_eq!(
                reissued
                    .compiler_roles()
                    .original_selection(&owner)
                    .unwrap()
                    .0,
                direct
            );
            assert!(reissued
                .native_availability()
                .same_recorded_facts(reduced.native_availability()));
        }
    }
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn prior_source_home_links_bind_first_packagefree_and_packageful_targets() {
    let mut ingress = Vec::new();
    let mut promoted = BTreeMap::new();
    let ((prepared, checked), admission) = settle(|| {
        // Typed declaration stages import Display in their generated scaffold.
        let (endpoint, world, source) = open_world_with_primary_and_module(
            None,
            include_bytes!("../../tests/fixtures/world-native/PriorSourceModule.hs"),
            Some(capture_declared_scaffold_sources()?),
        )?;
        let checked = admit_prior_source_demands(&endpoint, &world, source)?;
        let mut initial = None;
        let prepared = prepare_world_cell_program_inner(
            Arc::clone(&checked),
            &mut |stage, segment| {
                let originals = &segment.originals;
                if stage == 4 {
                    segment.assert_actual_available_prior_source_inputs();
                }
                let ordinals = checked.stages()[stage].ordinals();
                assert_eq!(ordinals, [&[0][..], &[1], &[2, 3], &[4], &[5, 6]][stage]);
                if stage == 0 {
                    initial =
                        originals.artifact_entries().iter().find_map(|entry| {
                            match &entry.payload {
                                crate::artifact_inventory::ArtifactPayload::Canonical(
                                    interface,
                                ) if interface.module() == "Module" => Some(interface.clone()),
                                _ => None,
                            }
                        });
                    assert!(initial
                        .as_ref()
                        .expect("initial Module interface")
                        .can_prepare_original_from_core());
                }
                let supplied = originals
                    .receipt()
                    .modules
                    .iter()
                    .find(|row| row.module == "Module");
                if !matches!(stage, 2 | 4) {
                    assert!(supplied.is_none(), "unexpected Module issuance at {stage}");
                    return;
                }
                let supplied = supplied.expect("first demand supplies a Module fragment");
                assert_eq!(
                    supplied.origin,
                    certified_products::ProductOrigin::RetainedCore
                );
                let product = originals
                    .current_products()
                    .get(&supplied.unit, &supplied.module)
                    .expect("actual promoted Module");
                assert_eq!(Some(product.module_interface()), initial.as_ref());
                assert!(!product.original_native().is_complete());
                let exports = product
                    .original_native()
                    .group_binders()
                    .flat_map(|(_, binders)| binders)
                    .map(|symbol| symbol.occurrence.as_str())
                    .filter(|name| matches!(*name, "plainNumber" | "textNumber" | "unusedNumber"))
                    .collect::<BTreeSet<_>>();
                let wanted = if stage == 2 {
                    BTreeSet::from(["plainNumber", "unusedNumber"])
                } else {
                    BTreeSet::from(["textNumber"])
                };
                assert_eq!(exports, wanted, "first demand at stage {stage}");
                assert!(promoted.insert(stage, product.clone()).is_none());
                let item = certified_products::decode_segment_item_with_operation(
                    crate::checked_cell::world_output_bytes(
                        &checked,
                        &PathBuf::from(format!("item-{}/certified-products.cbor", ordinals[0])),
                    )
                    .unwrap(),
                    originals.operation(),
                )
                .unwrap();
                ingress.push((
                    ordinals[0],
                    originals.assert_home_contract_ingress_controls(&item),
                ));
            },
            &mut |_| {},
        )?;
        Ok((prepared, checked))
    });
    let program = prepared
        .seal(&admission)
        .expect("actual prior Source program END");
    assert_eq!(program.items().len(), 7);
    let mut unused_current = 0;
    let mut unused_prior = 0;
    let mut ordered_refusals = 0;
    let mut count_refusals = 0;
    for (item_ordinal, controls) in ingress {
        ordered_refusals += controls.ordered_refusals;
        count_refusals += controls.count_refusals;
        let products = program.items()[item_ordinal]
            .native_products()
            .expect("annotation controls belong to an executable stage");
        assert_first_demand_closure(products);
        let target = products.linked_native_target().unwrap();
        for (group, prior) in controls.unused {
            assert!(
                !target.acquired().any(|acquired| matches!(acquired.grant(), NativeCodeGrant::Home { binding, .. }
                    if binding.binding.artifact() == group.artifact && binding.original_ordinal == group.original_ordinal)),
                "the actual acquired closure contains no binding for the unused physical group"
            );
            match prior {
                certified_products::AnnotationOrigin::Current => unused_current += 1,
                certified_products::AnnotationOrigin::Prior => unused_prior += 1,
            }
        }
    }
    assert!(unused_current > 0, "actual unused CURRENT group premise");
    assert!(unused_prior > 0, "actual unused PRIOR group premise");
    assert!(
        count_refusals > 0,
        "actual package occurrence for empty-contract count refusal"
    );
    assert!(
        ordered_refusals > 0,
        "actual distinct ordered package-owner premise"
    );
    // The physical carriers differ. The canonical owner stays the same even
    // when the last target reuses a body from the first stage.
    assert_ne!(promoted[&2].owner(), promoted[&4].owner());
    assert_eq!(
        promoted[&2].home_code_owner(),
        promoted[&4].home_code_owner()
    );
    for (index, expected, stage, packageful) in [
        (2, "plainNumber", 2, false),
        (3, "unusedNumber", 2, false),
        (5, "textNumber", 4, true),
        (6, "plainNumber", 2, false),
    ] {
        let promoted = &promoted[&stage];
        let products = program.items()[index].native_products().unwrap();
        let target = products.linked_native_target().unwrap();
        let actual_binder = products
            .pending_imports()
            .iter()
            .find_map(|owner| match owner {
                certified_products::PendingImportOwner::Source { owner, binder, .. }
                    if owner.module == "Module" =>
                {
                    Some(binder)
                }
                _ => None,
            })
            .expect("target carries its actual prior Source binder");
        assert_eq!(actual_binder.occurrence, expected);
        assert!(
            target
                .acquired()
                .any(|acquired| match acquired.code().body() {
                    NativeCodeBody::Home(body) =>
                        body.owner().module == "Module"
                            && body
                                .exported_values()
                                .any(|(binder, _)| binder == actual_binder),
                    _ => false,
                }),
            "actual non-inline prior Source export must be selected"
        );
        let mut packages = 0;
        for acquired in target.acquired() {
            let NativeCodeBody::Home(body) = acquired.code().body() else {
                continue;
            };
            if body.owner().module != "Module" {
                continue;
            }
            let NativeCodeGrant::Home {
                binding, product, ..
            } = acquired.grant()
            else {
                panic!("HOME body retains actual HOME grant")
            };
            let exact = products
                .target_native_inputs()
                .certified_groups()
                .get(binding)
                .expect("selected prior Source group has its actual physical binding");
            assert!(
                product.same_issuance(exact),
                "acquisition preserves exact prior physical product and issuer"
            );
            assert!(
                certified_products::authenticates_original_native_group(
                    promoted,
                    body.original_ordinal(),
                    exact,
                ),
                "target {index} links the exact group issued at stage {stage}"
            );
            assert_eq!(exact.owner(), promoted.owner());
            assert_eq!(acquired.home_code_owner(), Some(body.owner()));
            assert_eq!(body.owner(), &promoted.home_code_owner());
            assert_eq!(body.fragment_sha256(), exact.group().fragment_sha256());
            assert_eq!(body.original_ordinal(), exact.group().original_ordinal());
            packages += acquired.imports().filter(|import| matches!(import, AcquiredNativeImport::Code { acquired, .. } if matches!(acquired.code().body(), NativeCodeBody::Package(_)))).count();
        }
        assert_eq!(packages > 0, packageful, "optimized package slot premise");
    }
    let initial = program.items()[0].native_products().unwrap();
    assert!(!initial.pending_imports().iter().any(|import| matches!(import,
        certified_products::PendingImportOwner::Source { owner, .. } if owner.module == "Module"
    )), "the first lowered item only imports Module for its interface");
    let first = initial.linked_native_target().unwrap();
    assert!(!first.acquired().any(|acquired| matches!(acquired.code().body(), NativeCodeBody::Home(body) if body.owner().module == "Module")), "initial target does not demand later bodies");
    let request = checked.native_demand_completion();
    let stage = &checked.stages()[0];
    let unknown = Arc::new(stage.as_ref().clone());
    let validation =
        PackageInterfaceValidation::with_inventory(Arc::clone(&checked.validation().inventory));
    assert!(
        request
            .checked_stage(&checked, &unknown, &validation)
            .is_err(),
        "equal cloned stage observations do not issue a stage"
    );
    assert!(
        request
            .checked_stage(&checked, stage, &PackageInterfaceValidation::default())
            .is_err(),
        "another operation cannot supply the predecessor witness"
    );
}

#[test]
#[ignore = "requires the declared rooted compiler service"]
fn same_stage_home_package_history_is_coherent_for_later_demand() {
    use crate::host_work::{HostWorkCounter as C, HostWorkObservation};
    for reverse in [false, true] {
        let observation = HostWorkObservation::new();
        let scope = observation.enter();
        let mut later_manifest = None;
        let (prepared, admission) = settle(|| {
            let (endpoint, world, source) = open_world_with_primary_and_module(
                None,
                include_bytes!("../../tests/fixtures/world-native/SameStagePackageHome.hs"),
                Some(capture_declared_scaffold_sources()?),
            )?;
            let template = include_str!("../../tests/fixtures/world-native/CellTemplate.hs")
                .replace(
                    "{{CELL_IMPORTS}}",
                    "import qualified Module\n{{CELL_IMPORTS}}",
                );
            let mut lines =
                include_str!("../../tests/fixtures/world-native/SameStagePackageDemands.hs")
                    .lines()
                    .collect::<Vec<_>>();
            if reverse {
                lines.swap(0, 1);
            }
            let plan = crate::compiler_world::plan_cell(
                &endpoint,
                &world,
                Arc::new(tidepool_extract_cmd::WorldCellRecipe {
                    source: lines.join("\n"),
                    environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
                }),
                None,
            )?;
            assert_eq!(plan.items().len(), 4);
            let origin = CompilerTransactionOrigin::current().unwrap();
            let subject = WorldCellAdmissionSubject::for_source_transaction(
                &origin,
                [23; 16],
                0,
                1,
                1,
                [b"same-stage native completion history".to_vec()],
            )?;
            use crate::cell_plan::WorldCellReservationRequest as Request;
            let bind = |generation, name: &str| Request::Bind {
                value: generation,
                bindings: vec![(
                    name.into(),
                    tidepool_repr::SessionVarId::from_extract(
                        tidepool_codegen::prepared_program::session_var_id(
                            &tidepool_repr::SessionModule::val(tidepool_repr::Generation(
                                generation,
                            ))
                            .module_name(),
                            name,
                        ),
                    ),
                )],
            };
            let mut requests = vec![
                bind(81, "firstResult"),
                bind(82, "secondResult"),
                Request::Declaration { declaration: 83 },
                bind(84, "laterResult"),
            ];
            if reverse {
                requests.swap(0, 1);
            }
            let reservation = plan.reserve(plan.issue_admission_token(subject, requests)?)?;
            let checked = crate::compiler_world::admit_world_cell_program(
                &endpoint,
                reservation,
                source.clone(),
                source,
                &origin,
            )?
            .map_err(|refusal| {
                CompileError::ExtractFailed(format!("World history refused: {refusal:?}"))
            })?;
            assert_eq!(checked.stages().len(), 3);
            assert_eq!(checked.stages()[0].ordinals(), &[0, 1]);
            assert_eq!(checked.stages()[1].ordinals(), &[2]);
            assert_eq!(checked.stages()[2].ordinals(), &[3]);
            let deliveries: Vec<_> = checked
                .stages()
                .iter()
                .flat_map(|stage| {
                    stage
                        .module_products()
                        .products()
                        .iter()
                        .filter(|row| row.module == "Module")
                        .map(move |row| (stage.index(), row))
                })
                .collect();
            let [(0, first)] = deliveries.as_slice() else {
                panic!("the later demand must reuse the first stage's delivery")
            };
            assert_eq!(
                first.coverage(),
                tidepool_repr::execution_schema::ModuleProductCoverage::Selected
            );
            let exports: BTreeSet<_> = first
                .groups
                .iter()
                .flat_map(|group| group.binders())
                .map(|binder| binder.occurrence.as_str())
                .collect();
            assert!(exports.contains("leaf") && exports.contains("parent"));
            assert!(checked
                .items()
                .iter()
                .all(|item| item.selected_runtime_inputs().inputs().is_empty()));
            prepare_world_cell_program_observing_home_contracts(checked, &mut |stage, originals| {
                if stage == 2 {
                    assert!(later_manifest
                        .replace(*originals.package_links().stage_id())
                        .is_none());
                }
            })
        });
        let program = prepared
            .seal(&admission)
            .expect("later demand keeps exact native history");
        drop(scope);
        let work = observation.snapshot();
        assert!(
            work.get(C::NativeCodeLinkOccurrence) > 0,
            "initial demand must link code"
        );
        assert!(
            work.get(C::NativeCodeReuseHomeOccurrence) > 0,
            "the held HOME head must bypass the SCC linker"
        );
        assert!(
            work.get(C::NativeCodeReusePackageOccurrence) > 0,
            "the corroborating package graph must reuse closed code"
        );
        let demanded = work.get(C::NativeClosureDemandNodeVisit);
        let edges = work.get(C::NativeClosureDemandEdgeVisit);
        let borrowed = work.get(C::NativeClosureReuseNode);
        let internal = work.get(C::NativeClosureReuseEdge);
        let constructed = work.get(C::NativeClosureConstructionNodeVisit);
        let reused = work.get(C::NativeClosureWholeOwnerReuse);
        let interior = work.get(C::NativeClosureInheritedInteriorVisit);
        assert!(
            reused > 0,
            "the later target must adopt the shared package slice"
        );
        let checked = work.get(C::NativeClosureConstructionEdgeVisit);
        assert_eq!(
            constructed, demanded,
            "one record pass over the selected occurrences"
        );
        assert!(borrowed > 0 && internal > 0);
        assert!(
            checked < 2 * edges,
            "inherited slots must avoid redundant checks and selector allocation"
        );
        eprintln!("native closure reverse={reverse} demanded={demanded} slots={edges} held={borrowed} internal={internal} record_visits={constructed} checked_or_issued={checked} reused_slices={reused} inherited_visits={interior}");
        let targets = [0, 1, 3].map(|index| {
            program.items()[index]
                .native_products()
                .unwrap()
                .linked_native_target()
                .unwrap()
        });
        // The later target shares the leaf across a declaration boundary.
        // Check its complete grant chain against the new manifest.
        assert!(
            crate::linked_native::tests::assert_borrowed_cohort_witnesses(
                targets[0],
                targets[2],
                later_manifest.expect("later demand supplied its stage manifest"),
            ) > 0,
            "later demand must borrow a package-bearing HOME group across manifests"
        );
        let mut shared_package_homes = 0;
        for first in targets[0].acquired() {
            let NativeCodeGrant::Home { binding, product } = first.grant() else {
                continue;
            };
            if product.owner().module != "Module" || package_children(&first).is_empty() {
                continue;
            }
            shared_package_homes += 1;
            for target in &targets[1..] {
                let next = target
                    .closure()
                    .home(binding)
                    .expect("parent retains the shared leaf");
                assert_eq!(first.code(), next.code());
                let NativeCodeGrant::Home {
                    product: next_product,
                    ..
                } = next.grant()
                else {
                    unreachable!()
                };
                assert!(product.same_issuance(next_product));
                let before = package_children(&first);
                let after = package_children(&next);
                assert_eq!(before.len(), after.len());
                for (before, after) in before.iter().zip(&after) {
                    assert_eq!(
                        before.occurrence(),
                        after.occurrence(),
                        "preserve the actual package acquisition"
                    );
                    assert_eq!(before.code(), after.code());
                }
            }
        }
        assert!(
            shared_package_homes > 0,
            "the real HOME leaf must carry package imports"
        );
    }
}

fn open_empty_world() -> Result<
    (
        AdmittedCompilerEndpoint,
        Arc<CompilerWorld>,
        WorldSourceSelection,
    ),
    CompileError,
> {
    open_empty_world_with_primary(None)
}

fn open_empty_world_with_primary(
    primary: Option<Arc<crate::declaration_join::ExactDeclarationContext>>,
) -> Result<
    (
        AdmittedCompilerEndpoint,
        Arc<CompilerWorld>,
        WorldSourceSelection,
    ),
    CompileError,
> {
    open_world_with_primary_and_module(primary, b"module Module where\n", None)
}

fn capture_declared_scaffold_sources() -> Result<CapturedCompilerSourceRoot, CompileError> {
    use std::io::Read;

    let root = PathBuf::from(
        std::env::var_os(crate::toolchain::ENV_PRELUDE_DIR).ok_or_else(|| {
            CompileError::ExtractFailed("missing declared World scaffold source resource".into())
        })?,
    );
    let files = crate::cache::source_root_manifest(&root)
        .map_err(|error| CompileError::ExtractFailed(error.to_string()))?;
    let mut remaining = CapturedCompilerSources::capture_byte_allowance()?;
    let mut bodies = BTreeMap::new();
    for (relative, digest) in &files {
        let path = root.join(relative);
        let length = std::fs::metadata(&path)?.len();
        let framed = 8u64
            .checked_add(relative.as_os_str().len() as u64)
            .and_then(|size| size.checked_add(length))
            .ok_or_else(|| {
                CompileError::ExtractFailed("World scaffold source size overflow".into())
            })?;
        remaining = remaining.checked_sub(framed).ok_or_else(|| {
            CompileError::ExtractFailed(
                "declared World scaffold sources exceed capture allowance".into(),
            )
        })?;
        let mut body = Vec::new();
        std::fs::File::open(&path)?
            .take(length.saturating_add(1))
            .read_to_end(&mut body)?;
        if body.len() as u64 != length || blake3::hash(&body).to_hex().as_str() != digest {
            return Err(CompileError::ExtractFailed(
                "declared World scaffold source changed during capture".into(),
            ));
        }
        bodies.insert(relative.clone(), Arc::<[u8]>::from(body));
    }
    if !bodies.contains_key(Path::new("Tidepool/Inspection/Display.hs")) {
        return Err(CompileError::ExtractFailed(
            "declared World scaffold sources lack Tidepool.Inspection.Display".into(),
        ));
    }
    let manifest = crate::cache::SourceRootManifest::from_file_digests(files)
        .map_err(|error| CompileError::ExtractFailed(error.to_string()))?;
    Ok(CapturedCompilerSourceRoot { manifest, bodies })
}

fn open_world_with_primary_and_module(
    primary: Option<Arc<crate::declaration_join::ExactDeclarationContext>>,
    body: &[u8],
    scaffold: Option<CapturedCompilerSourceRoot>,
) -> Result<
    (
        AdmittedCompilerEndpoint,
        Arc<CompilerWorld>,
        WorldSourceSelection,
    ),
    CompileError,
> {
    open_world_with_named_module(primary, "Module.hs", body, scaffold)
}

fn module_source_root(file: &str, body: &[u8]) -> CapturedCompilerSourceRoot {
    CapturedCompilerSourceRoot {
        manifest: crate::cache::SourceRootManifest::from_file_digests([(
            PathBuf::from(file),
            blake3::hash(body).to_hex().to_string(),
        )])
        .expect("actual captured source manifest"),
        bodies: BTreeMap::from([(PathBuf::from(file), Arc::<[u8]>::from(body))]),
    }
}

fn open_world_with_named_module(
    primary: Option<Arc<crate::declaration_join::ExactDeclarationContext>>,
    file: &str,
    body: &[u8],
    scaffold: Option<CapturedCompilerSourceRoot>,
) -> Result<
    (
        AdmittedCompilerEndpoint,
        Arc<CompilerWorld>,
        WorldSourceSelection,
    ),
    CompileError,
> {
    let configured = crate::toolchain::CompilerDeploymentConfiguration::from_env()
        .expect("declared compiler deployment");
    let (endpoint, _, _) = crate::toolchain::bind_admitted_extract_endpoint(&configured)
        .expect("configured compiler endpoint");
    let endpoint =
        AdmittedCompilerEndpoint::from_bound(endpoint).expect("admitted compiler endpoint");
    let root = Arc::new(test_support::compiler_input_directory()?);
    std::fs::write(root.path().join(file), body)?;
    let mut roots = vec![module_source_root(file, body)];
    roots.extend(scaffold);
    let sources = Arc::new(CapturedCompilerSources::from_captured_roots(
        roots,
        Arc::from(&b"world-selection-source"[..]),
        root,
    )?);
    let source = WorldSourceSelection::new(*sources.seal(), "world-selection-source")?;
    let inputs = ModuleCandidateOffer::compiler_world_inputs(
        primary,
        VisibleWorldBindings::from_published_bindings(0, std::iter::empty())?,
        sources,
        CompilerWorldLexicalSurface::from_import_lines(Vec::new(), None)?,
    )?;
    let world = crate::compiler_world::open_world(inputs, &endpoint)?;
    Ok((endpoint, world, source))
}

fn settle<T>(action: impl FnOnce() -> Result<T, CompileError>) -> (T, HostAdmissionCancellation) {
    let settled = settle_compiler_transaction_cancellable(
        CompilerTransactionCancellation::new(),
        |_| {},
        action,
    );
    if let Err(error) = settled.action() {
        panic!(
            "actual compiler selection control failed: {error:?}; END: {:?}",
            settled.close()
        );
    }
    assert!(matches!(settled.close(), CompilerTransactionClose::Clean));
    let admission = settled
        .host_admission_cancellation()
        .expect("issued END")
        .clone();
    (
        settled
            .into_outcome()
            .action
            .expect("actual compiler output"),
        admission,
    )
}

fn prepare_checked(
    endpoint: &AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    source: &WorldSourceSelection,
    body: &str,
    operand: Option<Arc<CompilerWorldCellOperand>>,
    values: &[(u64, &str)],
) -> Result<Arc<CheckedWorldCellProgram>, CompileError> {
    let template = match operand.as_ref() {
        Some(operand) => {
            let symbol = operand.symbol();
            include_str!("../../tests/fixtures/world-native/SelectionTemplate.hs")
                .replace("{{OPERAND_MODULE}}", &symbol.module)
                .replace("{{OPERAND_BINDER}}", &symbol.occurrence)
        }
        None => include_str!("../../tests/fixtures/world-native/CellTemplate.hs").into(),
    };
    prepare_checked_with_template(
        endpoint,
        world,
        source,
        body.into(),
        operand,
        values,
        template.into(),
    )
}

fn prepare_package_checked(
    endpoint: &AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    source: &WorldSourceSelection,
    body: &str,
    values: &[(u64, &str)],
) -> Result<Arc<CheckedWorldCellProgram>, CompileError> {
    prepare_checked_with_template(
        endpoint,
        world,
        source,
        body.into(),
        None,
        values,
        include_str!("../../tests/fixtures/world-native/PackageCellTemplate.hs").replace(
            "{{CELL_IMPORTS}}",
            "import qualified Module\n{{CELL_IMPORTS}}",
        ),
    )
}

fn prepare_checked_with_template(
    endpoint: &AdmittedCompilerEndpoint,
    world: &Arc<CompilerWorld>,
    source: &WorldSourceSelection,
    body: String,
    operand: Option<Arc<CompilerWorldCellOperand>>,
    values: &[(u64, &str)],
    template: String,
) -> Result<Arc<CheckedWorldCellProgram>, CompileError> {
    let plan = crate::compiler_world::plan_cell(
        endpoint,
        world,
        Arc::new(tidepool_extract_cmd::WorldCellRecipe {
            source: body,
            environment: tidepool_extract_cmd::WorldCellEnvironment::Custom(template),
        }),
        operand,
    )?;
    admit_checked_plan(endpoint, &plan, source, None, values)
}

fn admit_checked_plan(
    endpoint: &AdmittedCompilerEndpoint,
    plan: &Arc<crate::cell_plan::CompilerWorldCellPlan>,
    source: &WorldSourceSelection,
    prefix: Option<crate::cell_plan::WorldCellReservationRequest>,
    values: &[(u64, &str)],
) -> Result<Arc<CheckedWorldCellProgram>, CompileError> {
    let expressions = values.is_empty() && prefix.is_none();
    if expressions {
        assert!(!plan.items().is_empty());
        assert!(plan
            .items()
            .iter()
            .all(|item| item.kind() == crate::cell_plan::ParsedCellPlanKind::Expression));
    } else {
        assert_eq!(
            plan.items().len(),
            values.len() + usize::from(prefix.is_some())
        );
    }
    let origin = CompilerTransactionOrigin::current().expect("actual compiler transaction");
    let subject = WorldCellAdmissionSubject::for_source_transaction(
        &origin,
        [17; 16],
        0,
        1,
        1,
        [b"compiler-only physical selection control".to_vec()],
    )?;
    let requests: Vec<_> = if expressions {
        plan.items()
            .iter()
            .map(|_| crate::cell_plan::WorldCellReservationRequest::Expression)
            .collect()
    } else {
        values
            .iter()
            .map(
                |(generation, name)| crate::cell_plan::WorldCellReservationRequest::Bind {
                    value: *generation,
                    bindings: vec![(
                        (*name).into(),
                        tidepool_repr::SessionVarId::from_extract(
                            tidepool_codegen::prepared_program::session_var_id(
                                &tidepool_repr::SessionModule::val(tidepool_repr::Generation(
                                    *generation,
                                ))
                                .module_name(),
                                name,
                            ),
                        ),
                    )],
                },
            )
            .collect()
    };
    let requests = prefix.into_iter().chain(requests).collect();
    let reservation = plan.reserve(plan.issue_admission_token(subject, requests)?)?;
    crate::compiler_world::admit_world_cell_program(
        endpoint,
        reservation,
        source.clone(),
        source.clone(),
        &origin,
    )?
    .map_err(|refusal| {
        CompileError::ExtractFailed(format!("actual World producer refused: {refusal:?}"))
    })
}

struct OperandSelectionExpectation {
    owner: crate::declaration_join::ExactModuleIdentity,
    artifact: crate::artifact_inventory::ArtifactId,
    compiler_selected: bool,
    runtime_demanded: bool,
}

fn assert_physical_selection(
    checked: &Arc<CheckedWorldCellProgram>,
    operand: Option<&CompilerWorldCellOperand>,
) -> Result<Option<OperandSelectionExpectation>, CompileError> {
    let produced_owners = [51, 52].map(|generation| crate::declaration_join::ExactModuleIdentity {
        unit: "main".into(),
        module: tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation))
            .module_name(),
    });
    for owner in &produced_owners {
        assert!(
            checked
                .primary_inputs()
                .inputs()
                .compiler_source_support()
                .compiler_roles()
                .get(owner)
                .is_none(),
            "the original request cannot supply the newly produced value owner"
        );
    }
    let mut validation =
        PackageInterfaceValidation::with_inventory(checked.validation().inventory.clone());
    let produced = crate::checked_cell::CheckedValueInputs::capture_world_produced_types(
        checked,
        &mut validation,
    )?;
    let physical = produced.for_segment(0..2)?;
    let recaptured = crate::checked_cell::CheckedValueInputs::capture_world_produced_types(
        checked,
        &mut validation,
    )?;
    for generation in [51, 52] {
        assert_eq!(
            physical.current_interface(generation)?.artifact_id(),
            recaptured.current_interface(generation)?.artifact_id()
        );
    }
    let pending = crate::declaration_context::WorldProgramContinuation::begin(checked).open_next(
        checked,
        &physical,
        &mut validation,
        &mut |_| {},
    )?;
    let segment = pending.segment();
    let input = operand.map(|operand| {
        let artifact = operand.checked_row().certified_interface().artifact_id();
        let compiler_selected = checked.stages()[0]
            .compiler_rows()
            .iter()
            .any(|row| row.certified_interface().artifact_id() == artifact);
        let types = operand.checked_row().type_product();
        for entry in std::iter::once(types.leaf_entry())
            .chain(types.dependencies().values().map(|row| row.entry()))
        {
            assert!(
                checked
                    .primary_inputs()
                    .inputs()
                    .compiler_source_support()
                    .compiler_roles()
                    .get(&entry.descriptor.owner)
                    .is_none(),
                "operand TYPE custody must remain borrowed by the stage"
            );
            assert_eq!(
                segment
                    .originals
                    .captured_stage()
                    .compiler_inputs()
                    .role_projection()
                    .snapshot_roles()
                    .get(&entry.descriptor.owner)
                    .map(|role| role.interface()),
                compiler_selected.then_some(entry.descriptor.id),
                "the stage borrows only the compiler-selected operand TYPE closure"
            );
        }
        let owner = crate::declaration_join::ExactModuleIdentity {
            unit: operand.symbol().unit.clone(),
            module: operand.symbol().module.clone(),
        };
        let demanded = checked
            .item(0)
            .unwrap()
            .selected_runtime_inputs()
            .inputs()
            .iter()
            .any(|selected| {
                selected.origin() == WorldCellInputOrigin::CellOperand
                    && selected.session_var() == operand.session_var()
            });
        assert_eq!(
            segment
                .originals
                .captured_stage()
                .compiler_inputs()
                .role_projection()
                .snapshot_roles()
                .get(&owner)
                .map(|role| role.interface()),
            compiler_selected.then_some(artifact),
            "TYPE availability alone does not select an operand"
        );
        assert_eq!(
            segment
                .originals
                .source_selection()
                .interface_only_artifact(&owner),
            compiler_selected.then_some(artifact),
        );
        assert_eq!(
            segment
                .originals
                .value_entries()
                .iter()
                .any(|entry| entry.descriptor.id == artifact),
            compiler_selected,
            "only a compiler-selected operand is emitted as a captured value"
        );
        OperandSelectionExpectation {
            owner,
            artifact,
            compiler_selected,
            runtime_demanded: demanded,
        }
    });
    let relative = PathBuf::from("item-0");
    let path = checked
        .item(0)
        .expect("first checked item")
        .executable()
        .expect("executable")
        .manifest()
        .keys()
        .find(|path| {
            path.to_str()
                .is_some_and(|path| path.ends_with(".prepared.cbor"))
        })
        .expect("actual prepared bytes");
    let prepared_bytes = crate::checked_cell::world_output_bytes(checked, &relative.join(path))?;
    let program_artifact = crate::prepared_artifact::PreparedArtifact::parse_shared(
        Arc::new(prepared_bytes.as_ref().to_vec()),
        &crate::prepared_artifact::production_requirements()?,
        DecodeLimits::default(),
    )?;
    let program = program_artifact.bind_package_program();
    let mut cursor = segment
        .originals
        .bound_artifacts()
        .map_err(compiler_evidence_failure)?;
    let foreign = recaptured.for_item(0)?;
    let empty = physical.for_segment(0..0)?;
    for selected in [None, Some(&foreign), Some(&physical), Some(&empty)] {
        let receipt = certified_products::decode_segment_item_with_operation(
            crate::checked_cell::world_output_bytes(
                checked,
                &relative.join("certified-products.cbor"),
            )?,
            &validation.inventory,
        )
        .map_err(compiler_evidence_failure)?;
        let result = segment.originals.select_item(
            &mut cursor,
            receipt,
            &program,
            selected,
            &mut validation,
        );
        assert!(matches!(
            result,
            Err(certified_products::CertificationError::Mismatch(
                "item produced type selection differs from its physical segment"
            ))
        ));
    }
    // A valid but later selector cannot skip the current checked item.
    let later_selector = physical.for_item(1)?;
    let receipt = certified_products::decode_segment_item_with_operation(
        crate::checked_cell::world_output_bytes(
            checked,
            &relative.join("certified-products.cbor"),
        )?,
        &validation.inventory,
    )
    .map_err(compiler_evidence_failure)?;
    assert!(matches!(
        segment.originals.select_item(
            &mut cursor,
            receipt,
            &program,
            Some(&later_selector),
            &mut validation,
        ),
        Err(certified_products::CertificationError::OriginalClosure(_))
    ));
    let first: ProducedValueTypeInterfaces = physical.for_item(0)?;
    let receipt = certified_products::decode_segment_item_with_operation(
        crate::checked_cell::world_output_bytes(
            checked,
            &relative.join("certified-products.cbor"),
        )?,
        &validation.inventory,
    )
    .map_err(compiler_evidence_failure)?;
    let (certified, _, _, _) = segment
        .originals
        .select_item(
            &mut cursor,
            receipt,
            &program,
            Some(&first),
            &mut validation,
        )
        .map_err(compiler_evidence_failure)?;
    assert_item_prefix_keeps_closed_indexes(
        &certified,
        &[(
            produced_owners[0].clone(),
            physical.current_interface(51)?.artifact_id(),
        )],
    )?;
    let receipt = certified_products::decode_segment_item_with_operation(
        crate::checked_cell::world_output_bytes(
            checked,
            &relative.join("certified-products.cbor"),
        )?,
        &validation.inventory,
    )
    .map_err(compiler_evidence_failure)?;
    assert!(matches!(
        segment.originals.select_item(
            &mut cursor,
            receipt,
            &program,
            Some(&first),
            &mut validation,
        ),
        Err(certified_products::CertificationError::OriginalClosure(_))
    ));
    let current = physical.current_interface(51)?.artifact_id();
    let later = physical.current_interface(52)?.artifact_id();
    if let Some(selection) = &input {
        assert_eq!(
            certified
                .source_selection()
                .interface_only_artifact(&selection.owner),
            selection.compiler_selected.then_some(selection.artifact),
            "item projection preserves only compiler-selected operand TYPE"
        );
        assert_eq!(
            certified
                .data()
                .value_interfaces
                .iter()
                .any(|interface| interface.artifact_id() == selection.artifact),
            selection.compiler_selected,
            "item output and compiler-selected input remain distinct"
        );
    }
    assert!(certified
        .data()
        .value_interfaces
        .iter()
        .any(|interface| interface.artifact_id() == current));
    assert!(!certified
        .data()
        .value_interfaces
        .iter()
        .any(|interface| interface.artifact_id() == later));
    for (generation, expected) in [(51, Some(current)), (52, None)] {
        let owner = crate::declaration_join::ExactModuleIdentity {
            unit: "main".into(),
            module: tidepool_repr::SessionModule::val(tidepool_repr::Generation(generation))
                .module_name(),
        };
        assert_eq!(
            certified.source_selection().interface_only_artifact(&owner),
            expected
        );
    }
    let relative = PathBuf::from("item-1");
    let path = checked
        .item(1)
        .expect("second checked item")
        .executable()
        .expect("executable")
        .manifest()
        .keys()
        .find(|path| {
            path.to_str()
                .is_some_and(|path| path.ends_with(".prepared.cbor"))
        })
        .expect("actual second prepared bytes");
    let prepared_bytes = crate::checked_cell::world_output_bytes(checked, &relative.join(path))?;
    let program_artifact = crate::prepared_artifact::PreparedArtifact::parse_shared(
        Arc::new(prepared_bytes.as_ref().to_vec()),
        &crate::prepared_artifact::production_requirements()?,
        DecodeLimits::default(),
    )?;
    let program = program_artifact.bind_package_program();
    let receipt = certified_products::decode_segment_item_with_operation(
        crate::checked_cell::world_output_bytes(
            checked,
            &relative.join("certified-products.cbor"),
        )?,
        &validation.inventory,
    )
    .map_err(compiler_evidence_failure)?;
    let (second, _, _, _) = segment
        .originals
        .select_item(
            &mut cursor,
            receipt,
            &program,
            Some(&later_selector),
            &mut validation,
        )
        .map_err(compiler_evidence_failure)?;
    assert_item_prefix_keeps_closed_indexes(
        &second,
        &[
            (
                produced_owners[0].clone(),
                physical.current_interface(51)?.artifact_id(),
            ),
            (produced_owners[1].clone(), later),
        ],
    )?;
    let owner = crate::declaration_join::ExactModuleIdentity {
        unit: "main".into(),
        module: tidepool_repr::SessionModule::val(tidepool_repr::Generation(52)).module_name(),
    };
    assert!(!certified
        .compiler_inputs()
        .role_projection()
        .snapshot_roles()
        .contains_key(&owner));
    assert_eq!(
        second
            .compiler_inputs()
            .role_projection()
            .snapshot_roles()
            .get(&owner)
            .map(|role| role.interface()),
        Some(later)
    );
    Ok(input)
}

fn assert_item_prefix_keeps_closed_indexes(
    item: &certified_products::CapturedProducts,
    expected_prefix: &[(
        crate::declaration_join::ExactModuleIdentity,
        crate::artifact_inventory::ArtifactId,
    )],
) -> Result<(), CompileError> {
    let support = item.compiler_inputs().compiler_source_support();
    let roles = support.projection().snapshot_roles();
    for (owner, interface) in expected_prefix {
        let role = roles
            .get(owner)
            .expect("the completed item retains its produced TYPE prefix");
        assert_eq!(role.interface(), *interface);
        assert_eq!(
            role.original(),
            None,
            "produced value TYPE does not grant an Original role"
        );
        let recorded = support
            .recorded_rows()
            .get(owner)
            .expect("the exact TYPE prefix is durable");
        assert_eq!(recorded.interface(), *interface);
        assert_eq!(recorded.original(), None);
        assert!(recorded.native_choices().is_none());
        assert!(recorded.publication().is_none());
    }
    Ok(())
}
