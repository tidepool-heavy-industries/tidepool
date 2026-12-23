//! Small actual World history before actor startup and scheduling are involved.

use super::*;
use std::collections::BTreeMap;
use tidepool_repr::native_code::NativeCodeBody;
use tidepool_toolchain::artifact_inventory::CompilerInputRole;
use tidepool_toolchain::checked_cell::CellProgramItem;
use tidepool_toolchain::linked_native::AcquiredNativeImport;

fn deferred_carrier_interface(item: &CellProgramItem) -> [u8; 32] {
    let products = item.native_products().unwrap();
    let context = products.original_execution_context().unwrap();
    let descriptors = context.artifact_view().descriptors();
    let carrier: Vec<_> = descriptors
        .iter()
        .filter(|row| row.owner.unit == "main" && row.owner.module == "SegmentProbeSupport")
        .collect();
    let [interface] = carrier.as_slice() else {
        panic!("only a recoverable interface before first demand, found {carrier:?}");
    };
    assert_eq!(interface.kind, ArtifactKind::CanonicalModuleInterface);
    assert!(context
        .compiler_input_roles()
        .contains(&CompilerInputRole::InterfaceOnly {
            interface: interface.id,
        }));
    assert!(!products
        .linked_native_target()
        .unwrap()
        .acquired()
        .any(|acquired| {
            matches!(acquired.code().body(), NativeCodeBody::Home(body)
            if body.owner().module == "SegmentProbeSupport")
        }));
    interface.interface_sha256
}

#[test]
fn declarations_precede_first_native_demands_and_display_without_replaying_effects() {
    let subscriber = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .finish();
    let _tracing = tracing::subscriber::set_default(subscriber);
    let mut session = SemanticSession::durable();
    // The independent oracle uses ordinary values, not compiler graph identities
    // or the implementation of either captured helper.
    let expected = ghc_trace(
        "segmentRecord 11\nlet seed = (41 :: Int)\nsegmentRecord 12\nlet plain = seed\nsegmentRecord 13\nlet text = length \"forty-one\"\nsegmentRecord text\nsegmentRecord (plain + text)",
    );
    assert_eq!(expected, [11, 12, 13, 9, 50]);
    let before_effects = session.trace.clone();
    // segmentRecord belongs to the carrier itself. The fixture emits the
    // initial Print effects directly to keep the first demand at item 2.
    let imports = SourceImports::from_specs([
        "qualified Control.Monad.Freer as StageEff",
        "qualified Data.Text as StageText",
        "qualified SegmentProbeSupport as Carrier",
        "qualified Tidepool.Inspection.Display as StageDisplay",
    ]);
    session
        .execute_observed(
            "staged_world_first_demands",
            include_str!("fixtures/staged-world-first-demands.hs"),
            CellDeclarationExpectation::Total(2),
            SemanticChecks::ItemOrder { future_item: 4 },
            &imports,
            None,
            |program| {
                assert!(
                    before_effects.lock().is_empty(),
                    "actual compiler preparation and END cannot execute effects"
                );
                assert_eq!(program.items().len(), 8);
                for index in [1, 3] {
                    assert!(program.items()[index].native().is_none());
                    let declaration = program.items()[index]
                        .checked_item()
                        .planned_declaration()
                        .expect("each declaration retains its actual source certificate");
                    let owner = declaration.product().owner();
                    let (_, imports) = declaration
                        .original_home_imports()
                        .find(|(importer, _)| {
                            importer.unit == owner.unit && importer.module == owner.module
                        })
                        .expect("the original keeps its authenticated compiler dependencies");
                    assert!(
                        imports.iter().any(|imported| {
                            imported.unit == "main" && imported.module == "Tidepool.TextFormat"
                        }),
                        "protected TextFormat remains a compiler dependency at item {index}"
                    );
                    let source = declaration
                        .extend_source_surface(&Default::default())
                        .unwrap();
                    assert!(
                        !source.roots().iter().any(|imported| {
                            imported.unit == "main" && imported.module == "Tidepool.TextFormat"
                        }),
                        "compiler support must not become a lexical root at item {index}"
                    );
                }
                for (index, selected_value, obsolete_value) in [(2, 1, None), (4, 2, Some(1))] {
                    let original = program.items()[index]
                        .native_products()
                        .unwrap()
                        .original_execution_context()
                        .unwrap();
                    let selected = tidepool_repr::SessionModule::val(
                        tidepool_repr::Generation(selected_value),
                    )
                    .module_name();
                    let roles = original.compiler_input_roles();
                    assert!(
                        original.artifact_view().descriptors().iter().any(|descriptor| {
                            descriptor.owner.unit == "main"
                                && descriptor.owner.module == selected
                                && roles.contains(
                                    &CompilerInputRole::InterfaceOnly {
                                        interface: descriptor.id,
                                    },
                                )
                        }),
                        "item {index} selects the prior stage's produced {selected} as a TYPE input"
                    );
                    assert!(
                        !original.lexical_graph().iter().any(|node| {
                            node.owner.unit == "main" && node.owner.module == selected
                        }),
                        "same-cell produced TYPE input {selected} does not create an instance-scope root"
                    );
                    if let Some(generation) = obsolete_value {
                        let obsolete = tidepool_repr::SessionModule::val(
                            tidepool_repr::Generation(generation),
                        )
                        .module_name();
                        assert!(
                            !original.lexical_graph().iter().any(|node| {
                                node.owner.unit == "main" && node.owner.module == obsolete
                            }),
                            "a previous value is not a compiler-instance obligation of a later stage"
                        );
                    }
                }
                let interface = deferred_carrier_interface(&program.items()[0]);
                let first_declaration = program.items()[1]
                    .checked_item()
                    .planned_declaration()
                    .unwrap();
                assert!(!first_declaration.recovery_products().iter().any(|product| {
                    product.owner().module == "SegmentProbeSupport"
                }), "an unrelated declaration must not prepare the carrier");
                // A stage may retain earlier receipts. Each new demand issues
                // just its missing groups under the original interface.
                let mut delivered = BTreeMap::new();
                for (index, expected) in [(2, "carrierBaseline"), (4, "lateCarrierTextLength")] {
                    let (_, products) = SupportCarrier::read(&program.items()[index]);
                    let mut matching = products.iter().filter(|row| row.group(expected).is_some());
                    let current = matching.next().expect("physical delivery of the requested helper");
                    assert!(matching.next().is_none());
                    assert_eq!(current.product.owner().skinny_iface_sha256, interface);
                    assert_eq!(current.coverage, ModuleProductCoverage::Selected);
                    for helper in ["carrierBaseline", "lateCarrierTextLength", "lateCarrierIncrement", "lateCarrierDouble", "lateCarrierNegate"] {
                        assert_eq!(current.group(helper).is_some(), helper == expected, "helper {helper} in item {index}");
                    }
                    delivered.insert(index, (current.product.home_code_owner(), current.required_key(expected)));
                }
                assert_eq!(delivered[&2].0, delivered[&4].0);
                assert_ne!(delivered[&2].1.artifact, delivered[&4].1.artifact);
                let mut demanded = BTreeMap::<usize, BTreeMap<String, usize>>::new();
                for (index, item) in program.items().iter().enumerate() {
                    let Some(products) = item.native_products() else {
                        continue;
                    };
                    let target = products
                        .linked_native_target()
                        .expect("an executable item retains its actual linked target");
                    let mut helpers = BTreeMap::new();
                    for (binding, acquired) in target.acquired_homes() {
                        let NativeCodeBody::Home(product) = acquired.code().body() else {
                            continue;
                        };
                        if product.owner().module != "SegmentProbeSupport" {
                            continue;
                        }
                        assert_eq!(product.owner(), &delivered[&2].0);
                        assert_eq!(acquired.home_code_owner(), Some(product.owner()));
                        for (binder, _) in product.exported_values() {
                            if matches!(
                                binder.occurrence.as_str(),
                                "carrierBaseline" | "lateCarrierTextLength" | "lateCarrierIncrement"
                                    | "lateCarrierDouble" | "lateCarrierNegate"
                            ) {
                                assert_eq!(binding.binding.artifact(), delivered[&index].1.artifact);
                                assert_eq!(binding.original_ordinal, delivered[&index].1.original_ordinal);
                                let packages = acquired
                                    .imports()
                                    .filter(|slot| {
                                        matches!(
                                            slot,
                                            AcquiredNativeImport::Code { acquired, .. }
                                                if matches!(acquired.code().body(), NativeCodeBody::Package(_))
                                        )
                                    })
                                    .count();
                                assert!(helpers
                                    .insert(binder.occurrence.clone(), packages)
                                    .is_none());
                            }
                        }
                    }
                    demanded.insert(index, helpers);
                }
                assert_eq!(
                    demanded[&2].get("carrierBaseline"),
                    Some(&0),
                    "the actual package-free helper is demanded after its declaration prefix"
                );
                assert!(
                    demanded[&4]
                        .get("lateCarrierTextLength")
                        .is_some_and(|slots| *slots > 0),
                    "the actual package-bearing helper must exercise ordered package slots"
                );
                for (index, helpers) in demanded {
                    let expected: &[&str] = match index {
                        2 => &["carrierBaseline"],
                        4 => &["lateCarrierTextLength"],
                        _ => &[],
                    };
                    assert_eq!(
                        helpers.keys().map(String::as_str).collect::<Vec<_>>(),
                        expected,
                        "exact helper grants at item {index}"
                    );
                }
            },
        )
        .unwrap();
    assert_eq!(session.observed(), expected);
    for name in ["stagedSeed", "stagedPlain", "stagedText"] {
        assert!(session
            .resident
            .current_binding_in(session.public, name)
            .is_some());
    }
    // The existing executor has published and retired the private scope. A new
    // admitted World cell must consume the surviving values without replay.
    session
        .execute(
            "staged_world_fresh_consumer",
            "segmentRecord (stagedPlain + stagedText + 1)",
            0,
        )
        .unwrap();
    assert_eq!(session.observed(), [11, 12, 13, 9, 50, 51]);
    session.assert_no_compiler_since_last_effect();

    session
        .execute_observed(
            "staged_world_cold_original",
            "stagedColdAnswer :: Int -> Int\nstagedColdAnswer value = Carrier.carrierBaseline value + 1\nsegmentRecord (stagedColdAnswer 51)",
            CellDeclarationExpectation::Total(1),
            SemanticChecks::None,
            &imports,
            None,
            |_| {},
        )
        .unwrap();
    assert_eq!(session.observed(), [11, 12, 13, 9, 50, 51, 52]);

    let mut cold = session.reopen_without_authored_source();
    for name in ["stagedSeed", "stagedPlain", "stagedText"] {
        assert!(
            cold.resident
                .current_binding_in(cold.public, name)
                .is_none(),
            "cold recovery must not reconstruct the lost heap binding {name}"
        );
    }
    assert_eq!(cold.observed(), [11, 12, 13, 9, 50, 51, 52]);
    cold.execute(
        "staged_world_cold_consumer",
        "segmentRecord (stagedColdAnswer 52)",
        0,
    )
    .unwrap();
    assert_eq!(cold.observed(), [11, 12, 13, 9, 50, 51, 52, 53]);
    cold.assert_no_compiler_since_last_effect();
    drop(cold);

    first_carrier_demand_after_reopen(&imports);
}

fn first_carrier_demand_after_reopen(imports: &SourceImports) {
    let mut session = SemanticSession::durable();
    let mut interface = None;
    session
        .execute_observed(
            "cold_before_carrier",
            "unusedSeed <- pure (1 :: Int)\ndata ColdMarker = ColdMarker",
            CellDeclarationExpectation::Total(1),
            SemanticChecks::None,
            imports,
            None,
            |program| {
                let [seed, declaration] = program.items() else {
                    panic!("a seed and a durable declaration before first demand");
                };
                interface = Some(deferred_carrier_interface(seed));
                let declaration = declaration.checked_item().planned_declaration().unwrap();
                assert!(!declaration
                    .recovery_products()
                    .iter()
                    .any(|product| { product.owner().module == "SegmentProbeSupport" }));
            },
        )
        .unwrap();
    let interface = interface.unwrap();
    let mut cold = session.reopen_without_authored_source();
    assert!(cold.observed().is_empty());
    let trace = cold.trace.clone();
    cold.execute_observed(
        "cold_first_carrier_demand",
        "segmentRecord (case ColdMarker of ColdMarker -> Carrier.lateCarrierTextLength \"cold\")",
        CellDeclarationExpectation::Total(0),
        SemanticChecks::None,
        imports,
        None,
        |program| {
            assert!(trace.lock().is_empty(), "no effects before execution");
            let [item] = program.items() else {
                panic!("one first-demand target after recovery");
            };
            let target = item
                .native_products()
                .unwrap()
                .linked_native_target()
                .unwrap();
            assert!(
                target.acquired().any(|acquired| {
                    matches!(acquired.code().body(), NativeCodeBody::Home(body)
                    if body.owner().unit == "main"
                        && body.owner().module == "SegmentProbeSupport"
                        && matches!(acquired.grant(), tidepool_toolchain::linked_native::NativeCodeGrant::Home { product, .. }
                            if product.owner().skinny_iface_sha256 == interface)
                        && body.exported_values().any(|(binder, _)|
                            binder.occurrence == "lateCarrierTextLength"))
                }),
                "recovered declaration permits first use of the package-bearing helper"
            );
        },
    )
    .unwrap();
    assert_eq!(cold.observed(), [4]);
    cold.assert_no_compiler_since_last_effect();
}

impl SemanticSession {
    fn reopen_without_authored_source(self) -> Self {
        let Self {
            resident,
            public_source,
            recipe,
            effects,
            recovery,
            trace,
            compiler_counts,
            cancel_after_record,
            _root: root,
            ..
        } = self;
        let recovery = recovery.expect("cold history starts with durable publication");
        let authority = recovery.owner.clone();
        drop(resident);
        drop(public_source);
        drop(recovery);
        // Only the frozen compilation inputs survive. Reopen with relocated
        // copies so neither the live support tree nor its old capture is used.
        let support = root.path().join("support");
        std::fs::remove_dir_all(&support).unwrap();
        let frozen = InputRecipe::capture(
            recipe.preamble.clone(),
            recipe.row.clone(),
            recipe.include.clone(),
        );
        assert_eq!(frozen.reference.bytes(), recipe.reference.bytes());
        drop(recipe);
        let authored = root.path().join("Tidepool/Session");
        assert!(
            authored.is_dir(),
            "the history must have written real source"
        );
        std::fs::remove_dir_all(&authored).unwrap();

        let recovery = crate::session::recovery_test_fixture::RecoveryFixture::reopen(authority);
        let recipe = frozen;
        let mut lib = SessionLib::open(
            SessionId(1011),
            root.path(),
            ModuleEnv::standalone_default(),
        )
        .unwrap()
        .with_validation_include(recipe.include.clone());
        tidepool_testing::with_settlement(|settlement| recovery.attach_root(&mut lib, settlement))
            .unwrap();
        let mut persistent = PersistentSession::new(Some(lib), 1024 * 1024);
        let public = persistent
            .recover_public_scope(&semantic_recovery_owner())
            .unwrap();
        // Restored bytes carry the exact declaration selection. A fresh live
        // notebook lease owns this machine's source admission and World setup.
        let public_source = persistent
            .adopt_initial_notebook_scope_with_source(public, None)
            .unwrap();
        let mut resident = ResidentSession::from_persistent_for_test(
            frunk::hlist![ProbeHandler {
                trace: trace.clone(),
                raw_result: None,
                compiler_counts: compiler_counts.clone(),
                cancel_after_record: cancel_after_record.clone(),
            }],
            QuietOutput,
            persistent,
        );
        resident
            .set_run_context(SessionRunContext {
                lexical_scope: public,
                ..SessionRunContext::ROOT
            })
            .unwrap();
        bootstrap_world_for(&mut resident, &recipe, &public_source);
        assert!(
            !authored.exists() && !support.exists(),
            "World setup must use retained declarations and captured support"
        );
        Self {
            resident,
            public,
            public_source,
            recipe,
            trace,
            compiler_counts,
            history_compiler_census: None,
            cancel_after_record,
            effects,
            recovery: Some(recovery),
            _root: root,
        }
    }
}

#[test]
fn boxed_tuple_family_displays_solo_four_and_maximum_arity_through_native_execution() {
    let rendered = Arc::new(CaptureMutex::new(Vec::new()));
    let mut session = SemanticSession::with_raw_result(Some(rendered.clone()));
    let imports = SourceImports::from_specs([
        "qualified Tidepool.Inspection.Display as StageDisplay",
        "qualified Tidepool.Inspection.Tree as StageTree",
        "Data.Tuple (Solo(MkSolo))",
    ]);
    session
        .execute_observed(
            "boxed_tuple_display",
            include_str!("fixtures/boxed-tuple-display.hs"),
            CellDeclarationExpectation::Total(0),
            SemanticChecks::None,
            &imports,
            None,
            |_| {},
        )
        .expect("the generated stdlib tuple dictionaries lower and execute natively");
    let expected_maximum = format!(
        "({})",
        (1..=64)
            .map(|index| index.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let actual: Vec<_> = rendered
        .lock()
        .iter()
        .map(|text| text.replace('\n', " "))
        .collect();
    assert_eq!(
        actual,
        [
            "MkSolo \"λ\"".to_owned(),
            "(\"λ\", Just 7, Right [1, 2], False)".to_owned(),
            expected_maximum,
            "MkSolo ".to_owned(),
            "(".to_owned()
        ]
    );
    session.assert_no_compiler_since_last_effect();
}

#[test]
fn accumulated_notebook_history_reports_source_traversal_work() {
    use tidepool_toolchain::timing::{
        HostWorkCounter as Counter, HostWorkObservation, InvocationTiming,
    };
    let subscriber = tracing_subscriber::fmt()
        .with_test_writer()
        .with_env_filter("exomonad_harness::timing=info")
        .finish();
    let _tracing = tracing::subscriber::set_default(subscriber);
    let mut session = SemanticSession::durable();
    for (index, source) in [
        "historyOne <- pure (41 :: Int)\nsegmentRecord historyOne",
        "historyTwo <- pure (historyOne + 1)\nsegmentRecord historyTwo",
        "historyThree <- pure (historyTwo + 1)\nsegmentRecord historyThree",
        "segmentRecord (historyOne + historyTwo + historyThree)",
    ]
    .into_iter()
    .enumerate()
    {
        let observation = HostWorkObservation::new();
        observation.scope(|| {
            let timing = InvocationTiming::start_summary("runtime.notebook_history", "cell");
            session
                .execute("source_traversal_history", source, 0)
                .unwrap();
            timing.finish(true);
        });
        let work = observation.snapshot();
        assert!(work.get(Counter::SourceDagNode) > 0);
        assert!(work.get(Counter::LexicalDagNode) > 0);
        assert!(work.get(Counter::GateDagNode) > 0);
        eprintln!(
            "source_traversal_history cell={} counters={work:?}",
            index + 1
        );
    }
    assert_eq!(session.observed(), [41, 42, 43, 126]);
}
