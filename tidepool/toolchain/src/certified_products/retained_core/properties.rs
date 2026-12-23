//! Hold physical code constant while changing the issuing dependency graph.

use super::super::tests::full_native_fixture;
use super::*;
use proptest::prelude::*;
use tidepool_repr::execution_schema::testing;

struct Delivery {
    dependency: CertifiedRecoveryProduct,
    consumer: CertifiedRecoveryProduct,
}

impl Delivery {
    fn issue(version: u8, generation: u8) -> Self {
        // Equal version labels are intentional. The child's physical code
        // still differs when a different retained generation is observed.
        let dependency = full_native_fixture(
            "Producer",
            vec![(
                3,
                vec![PendingImportOwner::Retained {
                    identity: testing::identity("Retained", "input"),
                    generation: generation.into(),
                }],
            )],
            version,
        );
        let consumer = full_native_fixture(
            "Consumer",
            vec![(
                11,
                vec![PendingImportOwner::Source {
                    owner: dependency.owner().clone(),
                    original_ordinal: 3,
                    binder: testing::identity("Producer", "entry_3"),
                }],
            )],
            17,
        );
        Self {
            dependency,
            consumer,
        }
    }

    fn choose<'a>(
        &self,
        available: &'a [CertifiedRecoveryProduct],
        observed: Option<&CachedHomeOwner>,
    ) -> CertResult<Option<&'a CertifiedRecoveryProduct>> {
        let canonical = self.consumer.module_interface();
        let owner = self.consumer.owner();
        let group = self.consumer.original_native().group(11).unwrap();
        let mut sources = HomeSourceMetadata::default();
        let operation = InventoryOperation::new(Default::default());
        let binder = testing::identity("Producer", "entry_3");
        let child = self.dependency.owner();
        if let Some(owner) = observed {
            sources.record(owner, 3, &binder, &operation)?;
        }
        let import = ReceiptImportOwner::Source {
            unit: child.unit.clone(),
            module: child.module.clone(),
            module_version: Some(child.module_version.clone()),
            original_ordinal: 3,
            binder,
        };
        let receipt = CertifiedModuleReceipt {
            origin: ProductOrigin::RetainedCore,
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            module_version: None,
            skinny_iface_sha256: owner.skinny_iface_sha256,
            product_sha256: owner.product_sha256,
            source_sha256: canonical.source_sha256(),
            dependency_witness_sha256: canonical.certificate_sha256(),
            groups: Arc::from([AcceptedGroup {
                original_ordinal: 11,
                globals: decode_home_witness(self.consumer.certification_bytes())?
                    .groups
                    .remove(0)
                    .globals,
                site_metadata: None,
            }]),
            interface_requirements: canonical.requirements().clone(),
        };
        let row = MatchedModule {
            coverage: ModuleProductCoverage::Complete,
            owner: owner.clone(),
            receipt: &receipt,
            interface: self.consumer.interface_bytes(),
            product_bytes: self.consumer.product_bytes(),
            package_bytes: self.consumer.package_imports_bytes(),
            groups: vec![MatchedGroup {
                group: group.group(),
                witness: &receipt.groups[0],
                imports: vec![import],
            }],
        };
        matching_original(
            &row,
            canonical,
            available,
            &sources,
            &BTreeMap::new(),
            &operation,
        )
    }
}

#[test]
fn full_physical_children_disambiguate_equal_nominal_source_imports() {
    let a = Delivery::issue(1, 11);
    let b = Delivery::issue(1, 12);
    let first = &a.consumer;
    let second = &b.consumer;
    assert_eq!(first.owner(), second.owner());
    assert_eq!(first.module_interface(), second.module_interface());
    assert_eq!(first.product_bytes(), second.product_bytes());
    assert_eq!(
        first.original_native().group(11).unwrap().imports(),
        second.original_native().group(11).unwrap().imports(),
    );
    assert_ne!(first.certification_bytes(), second.certification_bytes());
    assert_eq!(
        a.dependency.module_interface(),
        b.dependency.module_interface()
    );
    assert_ne!(a.dependency.product_bytes(), b.dependency.product_bytes());
    let delivered = |product: &CertifiedRecoveryProduct| {
        delivery_version(product.module_interface(), &product.owner().product_sha256)
    };
    assert_eq!(delivered(first), delivered(second));
    assert_ne!(delivered(&a.dependency), delivered(&b.dependency));
    let alternate_version = Delivery::issue(2, 11);
    for available in [
        [first.clone(), second.clone()],
        [second.clone(), first.clone()],
    ] {
        for target in [&a, &b] {
            let actual = target
                .choose(&available, Some(target.dependency.owner()))
                .unwrap()
                .unwrap();
            assert_eq!(
                actual.certification_bytes(),
                target.consumer.certification_bytes()
            );
        }
        for observed in [None, Some(alternate_version.dependency.owner())] {
            assert!(matches!(
                a.choose(&available, observed),
                Err(CertificationError::Mismatch("home source metadata owner"))
            ));
        }
    }
    assert!(a
        .choose(std::slice::from_ref(second), Some(a.dependency.owner()))
        .unwrap()
        .is_none());
    assert!(b
        .choose(std::slice::from_ref(first), Some(b.dependency.owner()))
        .unwrap()
        .is_none());
}

fn config() -> ProptestConfig {
    let mut config = ProptestConfig::default();
    if let Some(path) = option_env!("TIDEPOOL_PROPTEST_REGRESSIONS") {
        config.failure_persistence = Some(Box::new(
            proptest::test_runner::FileFailurePersistence::Direct(path),
        ));
    }
    config
}

proptest! {
    #![proptest_config(config())]
    #[test]
    fn delivery_matches_the_issued_graph_in_any_history(
        history in proptest::collection::vec((1u8..5, 1u8..5), 1..9),
        chosen in (1u8..5, 1u8..5),
    ) {
        let target = Delivery::issue(chosen.0, chosen.1);
        let expected = history.contains(&chosen);
        let mut available = history.into_iter().map(|(version,generation)|
            Delivery::issue(version,generation).consumer
        ).collect::<Vec<_>>();
        for _ in 0..2 {
            let selected = target.choose(&available, Some(target.dependency.owner())).unwrap();
            prop_assert_eq!(selected.is_some(), expected);
            if let Some(product) = selected {
                prop_assert_eq!(product.certification_bytes(), target.consumer.certification_bytes());
            }
            available.reverse();
        }
    }
}
