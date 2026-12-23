//! Exact TYPE evidence. Only compiler-selected roots and checked value closures
//! can issue this projection. It cannot carry executable or lexical permissions.

use super::*;

/// Exact canonical TYPE rows selected by an issued signature or value witness.
/// Source policy and executable authority remain with their separate owners.
#[derive(Clone, Debug)]
pub struct SelectedTypeInterfaces {
    support: crate::artifact_inventory::CompilerSourceSupport,
    producer: [u8; 32],
    identity: OnceLock<[u8; 32]>,
}

impl SelectedTypeInterfaces {
    pub fn toolchain_identity_sha256(&self) -> [u8; 32] {
        self.producer
    }
    pub fn semantic_sha256(&self) -> [u8; 32] {
        *self
            .identity
            .get_or_init(|| self.materialization_context().semantic_sha256())
    }
    /// Compare certified TYPE facts and their exact dependency bindings.
    /// This does not equate acquiring owners or confer Original/SOURCE rights.
    pub fn same_authenticated_interfaces(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.producer == other.producer && self.support.same_recorded_facts(&other.support))
    }
    pub fn select(
        &self,
        witnesses: &[&crate::checked_cell::CanonicalInputTypeWitness],
        signatures: &[&crate::checked_cell::ExactCheckedSignature],
    ) -> Result<Self, CompileError> {
        Self::from_support(&self.support, self.producer, witnesses, signatures)
    }
    pub(crate) fn compiler_source_support(
        &self,
    ) -> &crate::artifact_inventory::CompilerSourceSupport {
        &self.support
    }
    pub(super) fn materialization_context(&self) -> ExactDeclarationContext {
        ExactDeclarationContext::from_facts(DeclarationContextFacts {
            source_scope: SourceLexicalScope::default(),
            compiler_support: self.support.clone(),
            producer: self.producer,
            lexical: Default::default(),
            template_imports: None,
        })
    }
    pub(crate) fn prepare_compilation(
        &self,
        root: &Path,
        producer: &[u8],
    ) -> Result<ExactCompilationPlan, CompileError> {
        Arc::new(self.materialization_context()).prepare_compilation(root, producer)
    }
    pub(crate) fn with_host_value_interfaces(
        &self,
        values: &[Arc<CertifiedValueInterface>],
    ) -> Result<Self, CompileError> {
        for value in values {
            if value.interface().toolchain_identity_sha256() != self.producer {
                return Err(failure(
                    "host TYPE interface differs from its prototype producer",
                ));
            }
        }
        let support = self.support.admit_value_interfaces(values)?;
        Self::from_selected(&support, self.producer)
    }

    pub(super) fn from_selected(
        support: &crate::artifact_inventory::CompilerSourceSupport,
        producer: [u8; 32],
    ) -> Result<Self, CompileError> {
        let selected = support.selected_interfaces()?;
        let owners = selected.iter().map(|(owner, _)| owner.clone()).collect();
        Self::from_type_roots(support, producer, owners)
    }

    pub(super) fn from_support(
        support: &crate::artifact_inventory::CompilerSourceSupport,
        producer: [u8; 32],
        witnesses: &[&crate::checked_cell::CanonicalInputTypeWitness],
        signatures: &[&crate::checked_cell::ExactCheckedSignature],
    ) -> Result<Self, CompileError> {
        if producer == [0; 32] {
            return Err(failure("original type context lacks its compiler producer"));
        }
        let selected = support.selected_interfaces()?;
        let mut owners = BTreeSet::new();
        for witness in witnesses {
            for (unit, module, seal) in witness.interface_seals() {
                let owner = ExactModuleIdentity {
                    unit: unit.to_owned(),
                    module: module.to_owned(),
                };
                match selected.get(&owner) {
                    Some(entry) => {
                        if entry.descriptor.producer_sha256 != producer
                            || hex(&entry.descriptor.interface_sha256) != seal
                        {
                            return Err(failure(
                                "original input differs from its certified interface seal",
                            ));
                        }
                        owners.insert(owner);
                    }
                    None if unit == "main" || selected.is_home_unit(unit) => {
                        return Err(failure("original input lacks its certified home interface"));
                    }
                    None => {}
                }
            }
        }
        for name in witnesses
            .iter()
            .map(|witness| witness.signature())
            .chain(signatures.iter().copied())
            .flat_map(|signature| signature.names())
        {
            let owner = ExactModuleIdentity {
                unit: name.unit().to_owned(),
                module: name.module().to_owned(),
            };
            match selected.get(&owner) {
                Some(_) => {
                    owners.insert(owner);
                }
                None if name.unit() == "main" || selected.is_home_unit(name.unit()) => {
                    return Err(failure(
                        "original native signature lacks its certified Name owner",
                    ));
                }
                None => {}
            }
        }
        Self::from_type_roots(support, producer, owners.into_iter().collect())
    }

    pub(crate) fn from_type_roots(
        support: &crate::artifact_inventory::CompilerSourceSupport,
        producer: [u8; 32],
        owners: Vec<ExactModuleIdentity>,
    ) -> Result<Self, CompileError> {
        let selected = support.selected_interfaces()?;
        if producer == [0; 32]
            || owners.iter().any(|owner| {
                selected
                    .get(owner)
                    .is_none_or(|entry| entry.descriptor.producer_sha256 != producer)
            })
        {
            return Err(failure(
                "selected TYPE roots differ from their compiler producer",
            ));
        }
        Ok(Self {
            support: selected.type_interfaces_for_owners(owners)?,
            producer,
            identity: OnceLock::new(),
        })
    }

    /// Borrow the constructor-validated TYPE projection without revisiting its graph.
    pub(crate) fn from_checked_value(
        value: &crate::checked_cell::CheckedValueArtifact,
    ) -> Arc<SelectedTypeInterfaces> {
        value.type_interfaces().clone()
    }

    pub(super) fn from_checked_value_closure(
        expected: &crate::artifact_inventory::ExpectedCheckedValueClosure,
    ) -> Arc<Self> {
        Arc::new(Self {
            support: expected.support().clone(),
            producer: expected.producer(),
            identity: OnceLock::new(),
        })
    }

    pub(crate) fn from_checked_value_signature(
        value: &crate::checked_cell::CheckedValueArtifact,
        signature: &crate::checked_cell::ExactCheckedSignature,
    ) -> Result<SelectedTypeInterfaces, CompileError> {
        SelectedTypeInterfaces::from_support(
            value.compiler_source_support(),
            value
                .certified_interface()
                .interface()
                .toolchain_identity_sha256(),
            &[],
            &[signature],
        )
    }
}
