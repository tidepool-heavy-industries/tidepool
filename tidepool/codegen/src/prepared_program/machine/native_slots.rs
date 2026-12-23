use super::*;
use crate::binding_table::source_selections::WorldNativeDomainOwner;
use crate::binding_table::{
    BindingTable, SourceScopeAdmission, WorldNativeDomainRetirement, WorldNativeSlotPermit,
};
use crate::prepared_program::{
    NativeInstanceAttachment, NativeInstanceLease, PreparedNativeCode, ScopedNativeExport,
};
use crate::scope::{ScopeId, ScopeTree};
use std::sync::Weak;
use tidepool_repr::native_code::NativeCodeId;

/// One distinct marker per physical installation. Two installations may
/// share the same prepared code, and two registries may prepare distinct
/// images for one code ID. Witnesses hold only a weak marker.
pub(super) struct WorldNativeGroupMarker {
    code: Arc<PreparedNativeCode>,
}

impl RootAttachment {
    pub(super) fn native(code: Arc<PreparedNativeCode>) -> Self {
        Self::Native(Arc::new(WorldNativeGroupMarker { code }))
    }

    pub(super) fn native_binding(&self) -> Option<NativeCodeId> {
        match self {
            Self::Native(marker) => Some(marker.code.code().id()),
            Self::Attached | Self::Detached => None,
        }
    }
}

#[derive(Clone)]
pub struct WorldNativeInstanceWitness {
    instance: GroupInstanceId,
    marker: Weak<WorldNativeGroupMarker>,
    domain: Weak<WorldNativeDomainOwner>,
}

impl WorldNativeInstanceWitness {
    pub fn instance(&self) -> GroupInstanceId {
        self.instance
    }
}

/// An exclusive reservation for this machine. Dropping it cancels the
/// publication. No other installation or slot update can intervene between
/// checking occupancy and admitting the corresponding source roots.
#[must_use]
pub struct PreparedWorldNativeSlots<'machine, 'code> {
    machine: &'machine mut PreparedMachine<'code>,
    entries: Vec<(WorldNativeSlotPermit, GroupInstanceId)>,
    domains: HashMap<usize, NativeDomainSlots>,
    groups: HashMap<GroupInstanceId, HashSet<(usize, NativeCodeId)>>,
}

pub(super) struct NativeDomainSlots {
    owner: Weak<WorldNativeDomainOwner>,
    entries: HashMap<NativeCodeId, GroupInstanceId>,
}

impl PreparedWorldNativeSlots<'_, '_> {
    /// A literal has a slot but no mutable lease. Every managed export must
    /// enter this scope through its selected installation in this same step.
    pub fn admit(
        self,
        table: &mut BindingTable,
        tree: &ScopeTree,
        scope: ScopeId,
        attachments: Vec<NativeInstanceAttachment>,
    ) -> Result<SourceScopeAdmission, Vec<NativeInstanceAttachment>> {
        let mut expected = HashMap::with_capacity(attachments.len());
        for (permit, instance) in &self.entries {
            if !table.validate_native_slot_permit(tree, scope, permit) {
                return Err(attachments);
            }
            let request = permit.request();
            if !request
                .code()
                .image()
                .byte_tops
                .contains_key(&request.value())
            {
                expected.insert(
                    ScopedNativeExport {
                        domain: permit.domain(),
                        binding: request.binding_key(),
                        value: request.value(),
                    },
                    *instance,
                );
            }
        }
        for attachment in &attachments {
            let lease = attachment.lease();
            let export = ScopedNativeExport {
                domain: attachment.domain(),
                binding: lease.binding_key(),
                value: lease.value(),
            };
            if expected.remove(&export) != Some(lease.instance()) {
                return Err(attachments);
            }
        }
        if !expected.is_empty() {
            return Err(attachments);
        }
        let admission =
            table.register_source_instances_in_domains(tree, scope, attachments, self.machine)?;
        for (key, domain) in self.domains {
            if let Some(existing) = self.machine.native_domains.get_mut(&key) {
                existing.entries.extend(domain.entries);
            } else {
                self.machine.native_domains.insert(key, domain);
            }
        }
        for (group, aliases) in self.groups {
            if let Some(existing) = self.machine.native_groups.get_mut(&group) {
                existing.extend(aliases);
            } else {
                self.machine.native_groups.insert(group, aliases);
            }
        }
        Ok(admission)
    }
}

impl<'code> PreparedMachine<'code> {
    pub(super) fn native_request_error(permit: &WorldNativeSlotPermit) -> ExecutionError {
        ExecutionError::BatchSourceContract(Box::new(
            permit.request.code().image().top_exports[&permit.request.value()]
                .identity
                .clone(),
        ))
    }

    fn world_native_marker(
        &self,
        instance: GroupInstanceId,
        permit: &WorldNativeSlotPermit,
    ) -> Result<&Arc<WorldNativeGroupMarker>, ExecutionError> {
        let installed = self.programs.attached(instance.program())?;
        let RootAttachment::Native(marker) = &installed.attachment else {
            return Err(Self::native_request_error(permit));
        };
        if permit.owner.upgrade().is_none()
            || marker.code.code().id() != permit.request.binding_key()
            || !std::ptr::eq(installed.program.get(), marker.code.image().as_ref())
        {
            return Err(Self::native_request_error(permit));
        }
        Ok(marker)
    }

    /// Reconcile an actual selected anchor before considering lazy occupancy.
    /// Lookup issues no root and publishes no choice; native commit does both.
    pub fn lookup_world_native_slot(
        &self,
        permit: &WorldNativeSlotPermit,
        selected: Option<&NativeInstanceLease>,
    ) -> Result<Option<WorldNativeInstanceWitness>, ExecutionError> {
        let binding = permit.request.binding_key();
        if permit.owner.upgrade().is_none() {
            return Err(Self::native_request_error(permit));
        }
        let occupied = self
            .native_domains
            .get(&permit.domain_key())
            .filter(|domain| domain.owner.ptr_eq(&permit.owner))
            .and_then(|domain| domain.entries.get(&binding))
            .copied();
        let instance = if let Some(anchor) = selected {
            if anchor.binding_key() != permit.request.binding_key() {
                return Err(Self::native_request_error(permit));
            }
            self.handle_is_evaluated(anchor.handle())?;
            if occupied.is_some_and(|other| other != anchor.instance()) {
                return Err(Self::native_request_error(permit));
            }
            anchor.instance()
        } else if let Some(instance) = occupied {
            instance
        } else {
            return Ok(None);
        };
        let marker = Arc::downgrade(self.world_native_marker(instance, permit)?);
        Ok(Some(WorldNativeInstanceWitness {
            instance,
            marker,
            domain: permit.owner.clone(),
        }))
    }

    /// An immutable ID selects the graph. Only its installed marker can
    /// supply the actual image, export storage and definition facts.
    pub fn validate_world_native_witness(
        &self,
        witness: &WorldNativeInstanceWitness,
        permit: &WorldNativeSlotPermit,
    ) -> Result<&Arc<PreparedNativeCode>, ExecutionError> {
        let marker = self.world_native_marker(witness.instance, permit)?;
        if !witness.domain.ptr_eq(&permit.owner) || !witness.marker.ptr_eq(&Arc::downgrade(marker))
        {
            return Err(Self::native_request_error(permit));
        }
        Ok(&marker.code)
    }

    /// Reserve every mutable index slot before source custody commits. The
    /// groups may be newly staged, but no domain occupancy is visible yet.
    pub fn prepare_world_native_slot_publication(
        &mut self,
        entries: Vec<(WorldNativeSlotPermit, GroupInstanceId)>,
    ) -> Result<PreparedWorldNativeSlots<'_, 'code>, ExecutionError> {
        let mut domains = HashMap::<usize, NativeDomainSlots>::new();
        let mut groups = HashMap::<GroupInstanceId, HashSet<(usize, NativeCodeId)>>::new();
        for (permit, instance) in &entries {
            self.world_native_marker(*instance, permit)?;
            let key = permit.domain_key();
            let binding = permit.request.binding_key();
            let occupied = self
                .native_domains
                .get(&key)
                .and_then(|domain| domain.entries.get(&binding))
                .or_else(|| {
                    domains
                        .get(&key)
                        .and_then(|domain| domain.entries.get(&binding))
                });
            if occupied.is_some_and(|old| old != instance) {
                return Err(Self::native_request_error(permit));
            }
            domains
                .entry(key)
                .or_insert_with(|| NativeDomainSlots {
                    owner: permit.owner.clone(),
                    entries: HashMap::new(),
                })
                .entries
                .insert(binding, *instance);
            groups.entry(*instance).or_default().insert((key, binding));
        }
        self.native_domains.reserve(domains.len());
        self.native_groups.reserve(groups.len());
        for (key, additions) in &domains {
            if let Some(domain) = self.native_domains.get_mut(key) {
                domain.entries.reserve(additions.entries.len());
            }
        }
        for (group, additions) in &groups {
            if let Some(aliases) = self.native_groups.get_mut(group) {
                aliases.reserve(additions.len());
            }
        }
        Ok(PreparedWorldNativeSlots {
            machine: self,
            entries,
            domains,
            groups,
        })
    }

    pub fn retire_world_native_domains(
        &mut self,
        retired: impl IntoIterator<Item = WorldNativeDomainRetirement>,
    ) {
        for retired in retired {
            if let Some(domain) = self.native_domains.remove(&retired.key()) {
                for (binding, group) in domain.entries {
                    if let Some(aliases) = self.native_groups.get_mut(&group) {
                        aliases.remove(&(retired.key(), binding));
                        if aliases.is_empty() {
                            self.native_groups.remove(&group);
                        }
                    }
                }
            }
        }
    }

    pub(super) fn invalidate_world_native_group(&mut self, group: GroupInstanceId) {
        if let Some(aliases) = self.native_groups.remove(&group) {
            for (domain, binding) in aliases {
                if let Some(slots) = self.native_domains.get_mut(&domain) {
                    if slots.entries.get(&binding) == Some(&group) {
                        slots.entries.remove(&binding);
                    }
                    if slots.entries.is_empty() {
                        self.native_domains.remove(&domain);
                    }
                }
            }
        }
    }

    pub fn retain_world_native_export(
        &mut self,
        witness: &WorldNativeInstanceWitness,
        permit: &WorldNativeSlotPermit,
    ) -> Result<NativeInstanceAttachment, ExecutionError> {
        let installed = self.validate_world_native_witness(witness, permit)?;
        let request = if Arc::ptr_eq(installed, permit.request().code()) {
            permit.request().clone()
        } else {
            installed.request(permit.domain(), permit.request().value())?
        };
        let handle = self.retain_top(witness.instance.program(), request.value())?;
        self.handles.retain_native_instance(
            handle.raw,
            witness.instance.program(),
            permit.request.value(),
        );
        let lease = request.into_lease(witness.instance, handle);
        Ok(NativeInstanceAttachment::from_world_native_slot(
            lease,
            permit.clone(),
            witness.clone(),
        ))
    }

    pub fn world_native_literal_import(
        &self,
        witness: &WorldNativeInstanceWitness,
        permit: &WorldNativeSlotPermit,
    ) -> Result<BatchImport, ExecutionError> {
        let image = self.validate_world_native_witness(witness, permit)?.image();
        let value = permit.request.value();
        let export = &image.top_exports[&value];
        if export.rep != tidepool_repr::execution_schema::RuntimeRep::Address
            || !image.byte_tops.contains_key(&value)
        {
            return Err(Self::native_request_error(permit));
        }
        Ok(BatchImport::WorldNativeLiteral {
            permit: permit.clone(),
            witness: witness.clone(),
        })
    }

    pub(super) fn validate_world_native_literal_import(
        &self,
        permit: &WorldNativeSlotPermit,
        witness: &WorldNativeInstanceWitness,
        slot: &crate::prepared_program::plan::ImportSlot,
    ) -> Result<(), ExecutionError> {
        let image = self.validate_world_native_witness(witness, permit)?.image();
        let value = permit.request.value();
        let export = &image.top_exports[&value];
        let Some(literal) = slot.literal() else {
            return Err(Self::native_request_error(permit));
        };
        // Witness validation above already matched this request's HOME or
        // PACKAGE evidence with the exact attached producer image.
        if export.rep != tidepool_repr::execution_schema::RuntimeRep::Address
            || !export.evaluated
            || export.entry_signature.is_some()
            || &export.identity != literal.identity()
            || !literal.matches_producer(image, value)
        {
            return Err(Self::native_request_error(permit));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepared_program::{
        BatchImport, BatchLeaseRequest, BatchProgram, ImageRegistry, PreparedCallOptions,
        PreparedResult,
    };
    use crate::suspension::RealmId;
    use tidepool_repr::execution_schema::{
        testing, Atom, CertifiedGroup, ExprFrame, GlobalDecl, GlobalId, Group, HeapBinding,
        HeapRhs, HomeCertificate, HomeCodeOwner, PackageCodeOwner, PackageGroupCode,
        ResultContract, RuntimeRep, SignatureId, TopBinding, UpdatePolicy, ValueId, ValueRef,
        WireProgram,
    };

    fn fixture() -> (Arc<PreparedNativeCode>, Arc<CompiledProgram>) {
        fixture_bytes(b"package-slot")
    }

    fn fixture_wire(bytes: &[u8]) -> WireProgram {
        let mut package = testing::wire_program();
        package.signatures.push(package.signatures[0].clone());
        package.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        package
            .expressions
            .nodes
            .push(package.expressions.nodes[0].clone());
        package.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Local(ValueId(1)))]);
        let Group::NonRecursive(top) = &mut package.bindings[0] else {
            unreachable!()
        };
        top.binding.rhs = HeapRhs::Thunk {
            signature: SignatureId(0),
            update: UpdatePolicy::Memoize,
            captures: vec![],
            body: 0,
        };
        package.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", "result"),
            binding: HeapBinding {
                id: ValueId(1),
                rhs: HeapRhs::Function {
                    signature: SignatureId(1),
                    parameters: vec![],
                    captures: vec![],
                    body: 1,
                },
            },
        }));
        package.bindings.push(Group::NonRecursive(TopBinding {
            identity: testing::identity("Fixture", "bytes"),
            binding: HeapBinding {
                id: ValueId(2),
                rhs: HeapRhs::Bytes(bytes.to_vec()),
            },
        }));
        package
    }

    fn home_owner(certificate: u8) -> HomeCodeOwner {
        HomeCodeOwner {
            unit: "fixture".into(),
            module: "Fixture".into(),
            certificate: HomeCertificate([certificate; 32]),
        }
    }

    fn home_image(
        wire: WireProgram,
        owner: HomeCodeOwner,
        ordinal: u32,
    ) -> Arc<PreparedNativeCode> {
        let code = CertifiedGroup::admit(
            owner,
            testing::projected_group(wire, ordinal).unwrap(),
            vec![],
        )
        .unwrap()
        .code_identity();
        crate::prepared_program::native_code_tests::prepare_closed(
            tidepool_repr::native_code::NativeCodeBody::Home(code),
            &ImageRegistry::new(),
        )
    }

    fn fixture_bytes(bytes: &[u8]) -> (Arc<PreparedNativeCode>, Arc<CompiledProgram>) {
        (package_bytes(bytes, [3; 32]), consumer_fixture())
    }

    fn package_bytes(bytes: &[u8], interface_sha256: [u8; 32]) -> Arc<PreparedNativeCode> {
        versioned_package_bytes(bytes, interface_sha256, [4; 32])
    }

    fn versioned_package_bytes(
        bytes: &[u8],
        interface_sha256: [u8; 32],
        defining_version_sha256: [u8; 32],
    ) -> Arc<PreparedNativeCode> {
        let package = fixture_wire(bytes);
        let code = PackageGroupCode::admit(
            PackageCodeOwner {
                unit: "fixture".into(),
                module: "Fixture".into(),
                compiler_sha256: [1; 32],
                profile_sha256: [2; 32],
                interface_sha256,
                defining_version_sha256,
            },
            testing::projected_group(package, 3).unwrap(),
        )
        .unwrap();
        crate::prepared_program::native_code_tests::prepare_closed(
            tidepool_repr::native_code::NativeCodeBody::Package(code),
            &ImageRegistry::new(),
        )
    }

    fn consumer_fixture() -> Arc<CompiledProgram> {
        let mut consumer = testing::wire_program();
        consumer.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        consumer.signatures.push(consumer.signatures[0].clone());
        consumer.globals.push(GlobalDecl {
            identity: testing::identity("Fixture", "entry"),
            rep: RuntimeRep::LiftedRef,
            entry_signature: Some(SignatureId(1)),
            required_evaluated: false,
            required_generation: None,
        });
        consumer.expressions.nodes[0] = ExprFrame::Enter {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(1),
        };
        let consumer = Arc::new(
            CompiledProgram::compile_prepared_definitions(&testing::prepare(consumer).unwrap())
                .unwrap(),
        );
        consumer
    }

    fn literal_consumer(package: &Arc<PreparedNativeCode>) -> Arc<PreparedNativeCode> {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("LiteralConsumer", "entry");
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let binder = testing::identity("Fixture", "bytes");
        wire.globals.push(GlobalDecl {
            identity: binder.clone(),
            rep: RuntimeRep::Address,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        });
        let code = PackageGroupCode::admit(
            PackageCodeOwner {
                unit: "fixture".into(),
                module: "LiteralConsumer".into(),
                compiler_sha256: [1; 32],
                profile_sha256: [2; 32],
                interface_sha256: [5; 32],
                defining_version_sha256: [6; 32],
            },
            testing::projected_group(wire, 8).unwrap(),
        )
        .unwrap();
        crate::prepared_program::native_code_tests::prepare(
            tidepool_repr::native_code::NativeCodeBody::Package(code),
            vec![tidepool_repr::native_code::NativeCodePlanImport::External {
                code: package.code().clone(),
                value: ValueId(2),
            }],
            &[(package.code().id(), Arc::clone(package))].into(),
            &ImageRegistry::new(),
        )
    }

    fn home_literal(bytes: &[u8], owner: HomeCodeOwner, ordinal: u32) -> Arc<PreparedNativeCode> {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("Fixture", "bytes");
        top.binding.rhs = HeapRhs::Bytes(bytes.to_vec());
        wire.expressions.nodes.clear();
        home_image(wire, owner, ordinal)
    }

    fn home_literal_consumer(source: &Arc<PreparedNativeCode>) -> Arc<PreparedNativeCode> {
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("LiteralConsumer", "entry");
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::Address]);
        wire.expressions.nodes[0] =
            ExprFrame::Return(vec![Atom::Ref(ValueRef::Global(GlobalId(0)))]);
        let binder = testing::identity("Fixture", "bytes");
        wire.globals.push(GlobalDecl {
            identity: binder.clone(),
            rep: RuntimeRep::Address,
            entry_signature: None,
            required_evaluated: true,
            required_generation: None,
        });
        let mut owner = home_owner(9);
        owner.module = "LiteralConsumer".into();
        let code = tidepool_repr::execution_schema::CertifiedGroupCode::admit(
            owner,
            testing::projected_group(wire, 8).unwrap(),
        )
        .unwrap();
        crate::prepared_program::native_code_tests::prepare(
            tidepool_repr::native_code::NativeCodeBody::Home(code),
            vec![tidepool_repr::native_code::NativeCodePlanImport::External {
                code: source.code().clone(),
                value: ValueId(0),
            }],
            &[(source.code().id(), Arc::clone(source))].into(),
            &ImageRegistry::new(),
        )
    }

    fn permit(
        table: &mut BindingTable,
        tree: &ScopeTree,
        scope: ScopeId,
        product: &Arc<PreparedNativeCode>,
        value: u32,
    ) -> WorldNativeSlotPermit {
        let domain = table
            .native_domain_selection_in(tree, scope)
            .unwrap()
            .current();
        let request = product.request(domain, ValueId(value)).unwrap();
        table.native_slot_permit_in(tree, scope, &request).unwrap()
    }

    fn release_scope(
        table: &mut BindingTable,
        machine: &mut PreparedMachine<'_>,
        tree: &mut ScopeTree,
        scope: ScopeId,
    ) {
        for scope in tree.retire(scope) {
            let drained = table.drain_scope_with_sources(scope);
            machine.retire_world_native_domains(table.take_native_domain_retirements());
            assert!(drained.bindings.is_empty());
            for lease in drained.source_instances {
                assert!(machine.release(lease.handle()));
            }
        }
    }

    #[test]
    fn empty_world_parent_retains_package_choice_through_child_abort_and_live_closure() {
        let (package, consumer) = fixture();
        native_caf_history(package, consumer);
    }

    #[test]
    fn home_caf_choice_survives_child_retirement_without_crossing_fork_domains() {
        let image = home_image(fixture_wire(b"home-caf"), home_owner(1), 3);
        native_caf_history(image, consumer_fixture());
    }

    fn native_caf_history(product: Arc<PreparedNativeCode>, consumer: Arc<CompiledProgram>) {
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = ScopeTree::new();
        let parent = tree.mint_isolated();
        let a = tree.mint_isolated();
        let mut table = BindingTable::new();
        let empty = table.scope_snapshot(&tree, parent).unwrap();
        table
            .seed_world_execution_scope(&tree, parent, a, &empty)
            .unwrap();
        assert_eq!(
            table.scope_snapshot(&tree, parent).unwrap(),
            empty,
            "materializing the implicit parent's lifetime changes no semantic snapshot"
        );
        let first = permit(&mut table, &tree, a, &product, 0);
        assert!(machine
            .lookup_world_native_slot(&first, None)
            .unwrap()
            .is_none());
        let receipt = machine
            .install_shared_batch_with_leases(
                vec![
                    BatchProgram::Standalone {
                        image: consumer,
                        imports: vec![BatchImport::Source {
                            group: 1,
                            binding: ValueId(0),
                        }],
                    },
                    BatchProgram::Linked {
                        code: product.clone(),
                        imports: vec![],
                    },
                ],
                vec![BatchLeaseRequest::new(
                    1,
                    product.request(first.domain(), ValueId(0)).unwrap(),
                )],
            )
            .unwrap();
        let group = receipt.leases[0].instance();
        let staged = machine
            .prepare_world_native_slot_publication(vec![(first.clone(), group)])
            .unwrap();
        let admission = staged
            .admit(&mut table, &tree, a, receipt.source_attachments)
            .ok()
            .unwrap();
        let result = machine
            .run_entry_retained(
                receipt.programs[0],
                ValueId(0),
                &[],
                PreparedCallOptions {
                    observation_budget: 0,
                    collect_before_observation: true,
                },
                RealmId::ROOT,
            )
            .unwrap();
        let [PreparedResult::Managed(closure)] = result.values.as_slice() else {
            panic!("real native CAF returns its own closure")
        };
        let closure = *closure;
        assert!(machine
            .handle_is_evaluated(receipt.leases[0].handle())
            .unwrap());
        for lease in table.rollback_source_admission(a, &admission).unwrap() {
            assert!(machine.release(lease.handle()));
        }
        release_scope(&mut table, &mut machine, &mut tree, a);
        assert!(!table.validate_native_slot_permit(&tree, a, &first));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert!(
            machine.programs.attached(group.program()).is_ok(),
            "retained closure keeps actual CAF group live without table source roots"
        );
        let b = tree.mint_isolated();
        table
            .seed_world_execution_scope(&tree, parent, b, &empty)
            .unwrap();
        let sibling = permit(&mut table, &tree, b, &product, 1);
        let witness = machine
            .lookup_world_native_slot(&sibling, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            witness.instance(),
            group,
            "implicit live parent preserves domain identity"
        );
        let other = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram::Linked {
                    code: product.clone(),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    product.request(sibling.domain(), ValueId(1)).unwrap(),
                )],
            )
            .unwrap();
        assert!(
            machine
                .lookup_world_native_slot(&sibling, Some(&other.leases[0]))
                .is_err(),
            "actual different physical instance cannot replace canonical same-domain choice"
        );
        assert!(machine.release(other.leases[0].handle()));
        let attachment = machine
            .retain_world_native_export(&witness, &sibling)
            .unwrap();
        assert_eq!(
            machine.handle_current_pointer(closure),
            machine.handle_current_pointer(attachment.lease().handle())
        );
        let staged = machine
            .prepare_world_native_slot_publication(vec![(sibling.clone(), group)])
            .unwrap();
        staged
            .admit(&mut table, &tree, b, vec![attachment])
            .ok()
            .unwrap();
        let caf = permit(&mut table, &tree, b, &product, 0);
        let caf_witness = machine
            .lookup_world_native_slot(&caf, None)
            .unwrap()
            .unwrap();
        let caf_root = machine
            .retain_world_native_export(&caf_witness, &caf)
            .unwrap();
        assert!(
            machine
                .handle_is_evaluated(caf_root.lease().handle())
                .unwrap(),
            "sibling reuse preserves prior memoizing CAF update"
        );
        assert!(machine.release(caf_root.lease().handle()));
        let fork = tree.mint_isolated();
        table.seed_scope(&tree, b, fork);
        let fork_permit = permit(&mut table, &tree, fork, &product, 0);
        let selected = table
            .native_domain_selection_in(&tree, fork)
            .unwrap()
            .roots()
            .values()
            .next()
            .unwrap()
            .clone();
        let fork_witness = machine
            .lookup_world_native_slot(&fork_permit, Some(&selected))
            .unwrap()
            .unwrap();
        assert_eq!(
            fork_witness.instance(),
            group,
            "forked domain first honors inherited physical anchor"
        );
        let fork_root = machine
            .retain_world_native_export(&fork_witness, &fork_permit)
            .unwrap();
        let fork_publication = machine
            .prepare_world_native_slot_publication(vec![(fork_permit.clone(), group)])
            .unwrap();
        fork_publication
            .admit(&mut table, &tree, fork, vec![fork_root])
            .ok()
            .unwrap();
        let independent = tree.mint_isolated();
        let independent_permit = permit(&mut table, &tree, independent, &product, 0);
        assert!(
            machine
                .lookup_world_native_slot(&independent_permit, None)
                .unwrap()
                .is_none(),
            "independent vacant domain does not share another CAF"
        );
        let fresh = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram::Linked {
                    code: product.clone(),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    product
                        .request(independent_permit.domain(), ValueId(0))
                        .unwrap(),
                )],
            )
            .unwrap();
        assert_ne!(fresh.leases[0].instance(), group);
        assert!(
            !machine
                .handle_is_evaluated(fresh.leases[0].handle())
                .unwrap(),
            "independent domain receives its own unevaluated memoizing CAF"
        );
        let fresh_slots = machine
            .prepare_world_native_slot_publication(vec![(
                independent_permit.clone(),
                fresh.leases[0].instance(),
            )])
            .unwrap();
        fresh_slots
            .admit(&mut table, &tree, independent, fresh.source_attachments)
            .ok()
            .unwrap();
        let different_product = fixture_bytes(b"different-closed-code").0;
        let different = permit(&mut table, &tree, b, &different_product, 0);
        assert!(
            machine
                .lookup_world_native_slot(&different, None)
                .unwrap()
                .is_none(),
            "different linked code remains distinct within the same domain"
        );
        release_scope(&mut table, &mut machine, &mut tree, parent);
        let stale_child = tree.mint_isolated();
        assert!(
            table
                .seed_world_execution_scope(&tree, parent, stale_child, &empty)
                .is_err(),
            "an immutable snapshot cannot recreate a retired parent domain"
        );
        release_scope(&mut table, &mut machine, &mut tree, b);
        assert!(
            machine.lookup_world_native_slot(&first, None).is_err(),
            "retained snapshot or stale permit cannot revive dead parent domain"
        );
        release_scope(&mut table, &mut machine, &mut tree, independent);
        assert_eq!(
            machine.native_domains.len(),
            1,
            "only the actual fork's alias remains"
        );
        release_scope(&mut table, &mut machine, &mut tree, fork);
        assert!(
            machine.native_domains.is_empty(),
            "dead fork metadata disappears despite surviving closure"
        );
        assert!(machine.programs.attached(group.program()).is_ok());
        assert!(machine.release(closure));
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn linked_dependencies_select_instances_while_unrelated_roots_preserve_reuse() {
        check_linked_dependencies(
            package_bytes(b"first-dependency", [3; 32]),
            package_bytes(b"changed-dependency", [3; 32]),
            |wire| {
                tidepool_repr::native_code::NativeCodeBody::Package(
                    PackageGroupCode::admit(
                        PackageCodeOwner {
                            unit: "fixture".into(),
                            module: "LinkedConsumer".into(),
                            compiler_sha256: [1; 32],
                            profile_sha256: [2; 32],
                            interface_sha256: [3; 32],
                            defining_version_sha256: [4; 32],
                        },
                        testing::projected_group(wire, 1).unwrap(),
                    )
                    .unwrap(),
                )
            },
        );
    }

    #[test]
    fn equal_home_fragments_keep_both_certificate_choices_in_one_graph_and_domain() {
        use tidepool_repr::execution_schema::CertifiedGroupCode;
        use tidepool_repr::native_code::NativeCodeBody;

        // Only the child's original certificate differs. The consumer and
        // both byte-identical producers have the same binder and ordinal as
        // their respective counterparts.
        let provider = |certificate| home_image(fixture_wire(b"same"), home_owner(certificate), 3);
        check_linked_dependencies(provider(1), provider(2), |wire| {
            let mut owner = home_owner(3);
            owner.module = "LinkedConsumer".into();
            NativeCodeBody::Home(
                CertifiedGroupCode::admit(owner, testing::projected_group(wire, 1).unwrap())
                    .unwrap(),
            )
        });
    }

    fn check_linked_dependencies(
        first_provider: Arc<PreparedNativeCode>,
        next_provider: Arc<PreparedNativeCode>,
        consumer: impl FnOnce(WireProgram) -> tidepool_repr::native_code::NativeCodeBody,
    ) {
        use tidepool_repr::execution_schema::InventoryOperation;
        use tidepool_repr::native_code::{
            NativeCodeComponent, NativeCodePlan, NativeCodePlanImport,
        };

        let unrelated = package_bytes(b"unrelated-acquisition", [3; 32]);
        let mut wire = testing::wire_program();
        let Group::NonRecursive(top) = &mut wire.bindings[0] else {
            unreachable!()
        };
        top.identity = testing::identity("LinkedConsumer", "entry");
        wire.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        wire.globals.push(GlobalDecl {
            identity: testing::identity("Fixture", "entry"),
            rep: RuntimeRep::LiftedRef,
            entry_signature: Some(SignatureId(0)),
            required_evaluated: false,
            required_generation: None,
        });
        wire.expressions.nodes[0] = ExprFrame::Enter {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(0),
        };
        let body = consumer(wire);
        let registry = ImageRegistry::new();
        let plan = |provider: &PreparedNativeCode| NativeCodePlan {
            body: body.clone(),
            imports: vec![NativeCodePlanImport::External {
                code: provider.code().clone(),
                value: ValueId(0),
            }],
        };
        let prepare = |plans: &[NativeCodePlan], roots: &[usize]| {
            NativeCodeComponent::link(plans, roots, &InventoryOperation::new(Default::default()))
                .unwrap()
                .into_iter()
                .map(|linked| {
                    registry
                        .prepare_without_literal_imports(&linked)
                        .unwrap()
                        .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let first = prepare(&[plan(&first_provider)], &[0]).remove(0);
        let [changed, _, repeated] = prepare(
            &[
                plan(&first_provider),
                plan(&next_provider),
                NativeCodePlan {
                    body: unrelated.code().body().clone(),
                    imports: vec![],
                },
            ],
            &[1, 2, 0],
        )
        .try_into()
        .unwrap_or_else(|_| panic!("the three requested roots"));
        assert!(Arc::ptr_eq(&first, &repeated));
        assert!(!Arc::ptr_eq(&first, &changed));
        // Dependency images expose definitions, not host invocation entries.
        // Exercise the selected definition through an ordinary fresh target.
        let mut invocation = testing::wire_program();
        invocation.signatures[0].results = ResultContract::Returns(vec![RuntimeRep::LiftedRef]);
        invocation.globals.push(GlobalDecl {
            identity: testing::identity("LinkedConsumer", "entry"),
            rep: RuntimeRep::LiftedRef,
            entry_signature: Some(SignatureId(0)),
            required_evaluated: false,
            required_generation: None,
        });
        // A zero-argument function is already in WHNF: Enter would return
        // the function itself. Call executes its body and enters the provider CAF.
        invocation.expressions.nodes[0] = ExprFrame::Call {
            callee: Atom::Ref(ValueRef::Global(GlobalId(0))),
            signature: SignatureId(0),
            arguments: vec![],
        };
        let invocation = testing::prepare(invocation).unwrap();
        let target_registry = ImageRegistry::new();
        let target = |producer: &Arc<PreparedNativeCode>| {
            crate::prepared_program::PreparedNativeTarget::prepare(
                &invocation,
                std::iter::once(tidepool_repr::native_code::NativeCodeImport::Code {
                    code: producer.code().clone(),
                    value: ValueId(0),
                }),
                &Default::default(),
                &target_registry,
            )
            .unwrap()
        };
        let unrelated_retained = tidepool_repr::native_code::NativeRetainedRequirement::new(
            invocation.definitions().globals()[0].identity.clone(),
            1,
            None,
        );
        assert!(
            crate::prepared_program::PreparedNativeTarget::prepare(
                &invocation,
                std::iter::once(tidepool_repr::native_code::NativeCodeImport::Retained(
                    unrelated_retained
                )),
                &Default::default(),
                &target_registry,
            )
            .is_err(),
            "live handles cannot replace an unversioned code link"
        );
        let first_target = target(&first);
        let changed_target = target(&changed);
        assert!(Arc::ptr_eq(first_target.image(), changed_target.image()));
        assert!(Arc::ptr_eq(first.image(), repeated.image()));
        assert!(
            Arc::ptr_eq(first.image(), changed.image()),
            "body image cache is independent of linkage"
        );
        assert_eq!(first.code().id(), repeated.code().id());
        assert_ne!(first.code().id(), changed.code().id());

        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = ScopeTree::new();
        let scope = tree.mint_isolated();
        let mut table = BindingTable::new();
        let initial = permit(&mut table, &tree, scope, &first, 0);
        let install = |machine: &mut PreparedMachine<'_>,
                       code: &Arc<PreparedNativeCode>,
                       provider: &Arc<PreparedNativeCode>,
                       lease: &Arc<PreparedNativeCode>| {
            machine.install_shared_batch_with_leases(
                vec![
                    BatchProgram::Linked {
                        code: code.clone(),
                        imports: vec![BatchImport::Source {
                            group: 1,
                            binding: ValueId(0),
                        }],
                    },
                    BatchProgram::Linked {
                        code: provider.clone(),
                        imports: vec![],
                    },
                    BatchProgram::Target {
                        target: target(code),
                        imports: vec![BatchImport::Source {
                            group: 0,
                            binding: ValueId(0),
                        }],
                    },
                ],
                vec![BatchLeaseRequest::new(
                    0,
                    lease.request(initial.domain(), ValueId(0)).unwrap(),
                )],
            )
        };
        let before = machine.residency();
        assert!(
            matches!(
                install(&mut machine, &first, &next_provider, &first),
                Err(ExecutionError::BatchSourceContract(_))
            ),
            "equal child images cannot change the selected graph"
        );
        assert!(
            matches!(
                install(&mut machine, &first, &first_provider, &changed),
                Err(ExecutionError::BatchSourceContract(_))
            ),
            "a lease cannot relabel a shared body image"
        );
        assert_eq!(machine.residency(), before);
        let installed = install(&mut machine, &first, &first_provider, &first).unwrap();
        let instance = installed.leases[0].instance();
        let crossed = permit(&mut table, &tree, scope, &changed, 0);
        assert!(
            machine
                .prepare_world_native_slot_publication(vec![(crossed, instance)])
                .is_err(),
            "a first publication must not relabel a newly installed graph through its shared image",
        );
        assert!(
            machine
                .prepare_world_native_slot_publication(vec![(initial.clone(), instance)])
                .unwrap()
                .admit(&mut table, &tree, scope, vec![])
                .is_err(),
            "a managed slot needs its actual source root"
        );
        assert!(machine
            .lookup_world_native_slot(&initial, None)
            .unwrap()
            .is_none());
        let staged = machine
            .prepare_world_native_slot_publication(vec![(initial.clone(), instance)])
            .unwrap();
        staged
            .admit(&mut table, &tree, scope, installed.source_attachments)
            .ok()
            .unwrap();
        let repeated_permit = permit(&mut table, &tree, scope, &repeated, 0);
        let independent = ImageRegistry::new()
            .prepare_without_literal_imports(first.code())
            .unwrap()
            .unwrap();
        assert!(!Arc::ptr_eq(first.image(), independent.image()));
        let independent_permit = permit(&mut table, &tree, scope, &independent, 0);
        let anchor = &installed.leases[0];
        let repeated_witness = machine
            .lookup_world_native_slot(&independent_permit, Some(anchor))
            .unwrap()
            .expect("the independently prepared request selected the installed code");
        assert_eq!(repeated_witness.instance(), instance);
        let retained = table
            .retained_world_native_attachment(&independent_permit, &repeated_witness)
            .unwrap();
        machine.validate_source_attachment(&retained).unwrap();
        assert_eq!(retained.lease().handle(), anchor.handle());
        assert_eq!(
            machine
                .lookup_world_native_slot(&repeated_permit, None)
                .unwrap()
                .unwrap()
                .instance(),
            instance
        );
        let changed_permit = permit(&mut table, &tree, scope, &changed, 0);
        assert!(machine
            .lookup_world_native_slot(&changed_permit, None)
            .unwrap()
            .is_none());
        let next = install(&mut machine, &changed, &next_provider, &changed).unwrap();
        assert_ne!(next.leases[0].instance(), instance);
        let returned = machine
            .prepare_world_native_slot_publication(vec![(repeated_permit.clone(), instance)])
            .unwrap()
            .admit(&mut table, &tree, scope, next.source_attachments)
            .err()
            .expect("a live attachment for another graph must be returned");
        assert!(machine
            .lookup_world_native_slot(&changed_permit, None)
            .unwrap()
            .is_none());
        let staged = machine
            .prepare_world_native_slot_publication(vec![(
                changed_permit.clone(),
                next.leases[0].instance(),
            )])
            .unwrap();
        staged
            .admit(&mut table, &tree, scope, returned)
            .ok()
            .unwrap();
        assert_eq!(
            machine
                .lookup_world_native_slot(&repeated_permit, None)
                .unwrap()
                .unwrap()
                .instance(),
            instance
        );
        assert_eq!(
            machine
                .lookup_world_native_slot(&changed_permit, None)
                .unwrap()
                .unwrap()
                .instance(),
            next.leases[0].instance()
        );
        // Existing handles must carry the same code choice as new Source edges.
        // These two handles have equal signatures and point at the same body image.
        let existing = |lease: &NativeInstanceLease| {
            vec![BatchProgram::Target {
                target: first_target.clone(),
                imports: vec![BatchImport::Native {
                    handle: lease.handle(),
                }],
            }]
        };
        let before = machine.residency();
        assert!(matches!(
            machine.install_shared_batch(existing(&next.leases[0])),
            Err(ExecutionError::BatchSourceContract(_))
        ));
        assert!(
            matches!(
                machine.install_shared_batch(vec![BatchProgram::Target {
                    target: first_target.clone(),
                    imports: vec![BatchImport::Retained {
                        handle: installed.leases[0].handle(),
                        entry_signature: installed.leases[0].entry_signature().cloned(),
                    }]
                }]),
                Err(ExecutionError::BatchSourceContract(_))
            ),
            "a bare retained signature cannot stand in for the selected native root"
        );
        assert_eq!(machine.residency(), before);
        machine
            .install_shared_batch(existing(&installed.leases[0]))
            .unwrap();
        let observed = table.native_domain_selection_in(&tree, scope).unwrap();
        assert_eq!(observed.roots().len(), 2);
        for (code, expected) in [(&first, instance), (&changed, next.leases[0].instance())] {
            let export = crate::prepared_program::ScopedNativeExport {
                domain: observed.current(),
                binding: code.code().id(),
                value: ValueId(0),
            };
            assert_eq!(observed.roots()[&export].instance(), expected);
        }
        drop(observed);
        for programs in [&installed.programs, &next.programs] {
            let returned = machine
                .run_entry_retained(
                    programs[2],
                    ValueId(0),
                    &[],
                    PreparedCallOptions {
                        observation_budget: 0,
                        collect_before_observation: true,
                    },
                    RealmId::ROOT,
                )
                .unwrap();
            let [PreparedResult::Managed(returned)] = returned.values.as_slice() else {
                panic!("linked consumer returns the selected provider CAF")
            };
            let provider_thunk = machine.retain_top(programs[1], ValueId(0)).unwrap();
            assert!(machine.handle_is_evaluated(provider_thunk).unwrap());
            // Entry evaluation forces the provider CAF, whose result is its
            // second top-level closure. The original thunk is a different object.
            let provider_result = machine.retain_top(programs[1], ValueId(1)).unwrap();
            assert_eq!(
                machine.handle_current_pointer(*returned),
                machine.handle_current_pointer(provider_result)
            );
            assert!(machine.release(*returned));
            assert!(machine.release(provider_result));
            assert!(machine.release(provider_thunk));
        }
        release_scope(&mut table, &mut machine, &mut tree, scope);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn package_literal_batch_requires_the_selected_interface_and_producer_kind() {
        let package = package_bytes(b"same bytes", [3; 32]);
        let consumer = literal_consumer(&package);
        let inventory =
            |producer: &PreparedNativeCode| producer.image().package_literals(|_, _| Some([3; 32]));
        assert_eq!(inventory(&package).len(), 1);
        let batch = |producer: &Arc<PreparedNativeCode>, binding| {
            vec![
                BatchProgram::Linked {
                    code: consumer.clone(),
                    imports: vec![BatchImport::Source { group: 1, binding }],
                },
                BatchProgram::Linked {
                    code: producer.clone(),
                    imports: vec![],
                },
            ]
        };
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let valid = batch(&package, ValueId(2));
        BatchProgram::validate_closed(&valid).unwrap();
        machine.install_shared_batch(valid).unwrap();
        let before = machine.residency();
        let different_package = versioned_package_bytes(b"same bytes", [3; 32], [9; 32]);
        assert_ne!(package.code().id(), different_package.code().id());
        assert_eq!(inventory(&different_package).len(), 1);
        let crossed = batch(&different_package, ValueId(2));
        assert!(
            matches!(
                BatchProgram::validate_closed(&crossed),
                Err(ExecutionError::BatchSourceContract(_))
            ),
            "equal bytes and interface cannot substitute a different selected package version"
        );
        assert!(matches!(
            machine.install_shared_batch(crossed),
            Err(ExecutionError::BatchSourceContract(_))
        ));
        assert_eq!(machine.residency(), before);
        for (producer, value) in [
            (package_bytes(b"same bytes", [4; 32]), ValueId(2)),
            (home_literal(b"same bytes", home_owner(1), 3), ValueId(0)),
        ] {
            assert!(
                inventory(&producer).is_empty(),
                "cannot relabel an issued producer"
            );
            let invalid = batch(&producer, value);
            assert!(matches!(
                BatchProgram::validate_closed(&invalid),
                Err(ExecutionError::BatchSourceContract(_))
            ));
            assert!(matches!(
                machine.install_shared_batch(invalid),
                Err(ExecutionError::BatchSourceContract(_))
            ));
            assert_eq!(machine.residency(), before);
        }
    }

    #[test]
    fn native_slot_commit_refuses_failed_admission_conflicts_and_detached_group() {
        let (package, _) = fixture();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = ScopeTree::new();
        let scope = tree.mint_isolated();
        let mut table = BindingTable::new();
        let address = permit(&mut table, &tree, scope, &package, 2);
        let groups = machine
            .install_shared_batch(vec![BatchProgram::Linked {
                code: package.clone(),
                imports: vec![],
            }])
            .unwrap();
        let group = GroupInstanceId::from(groups[0]);
        machine.pin(group.program()).unwrap();
        let failed = machine
            .prepare_world_native_slot_publication(vec![(address.clone(), group)])
            .unwrap();
        drop(failed);
        assert!(
            machine
                .lookup_world_native_slot(&address, None)
                .unwrap()
                .is_none(),
            "cancelled precommit publishes no occupancy"
        );
        let staged = machine
            .prepare_world_native_slot_publication(vec![(address.clone(), group)])
            .unwrap();
        staged.admit(&mut table, &tree, scope, vec![]).ok().unwrap();
        // A later startup may prepare the same code in its own registry.
        // The selected slot must still refer to the actual installed image.
        let independent = package_bytes(b"package-slot", [3; 32]);
        assert_eq!(package.code().id(), independent.code().id());
        assert!(!Arc::ptr_eq(package.image(), independent.image()));
        let independent_address = permit(&mut table, &tree, scope, &independent, 2);
        let literal_witness = machine
            .lookup_world_native_slot(&independent_address, None)
            .unwrap()
            .unwrap();
        let literal_image = literal_consumer(&independent);
        let closed = vec![BatchProgram::Linked {
            code: literal_image.clone(),
            imports: vec![machine
                .world_native_literal_import(&literal_witness, &independent_address)
                .unwrap()],
        }];
        assert!(
            BatchProgram::validate_closed(&closed).is_err(),
            "closed recipes still reject physical World imports"
        );
        let installed_literal = machine.install_shared_batch(closed).unwrap()[0];
        let slot = &literal_image.image().import_slots[0];
        assert_eq!(
            machine.programs.retained[&installed_literal]
                .roots
                .read(slot.slot())
                .unwrap(),
            slot.literal().unwrap().storage().as_ptr() as u64,
            "literal imports use the importing image's authenticated bytes"
        );
        let before = machine.residency().programs;
        for other in [
            package_bytes(b"different-package-slot", [3; 32]),
            package_bytes(b"package-slot", [4; 32]),
            versioned_package_bytes(b"package-slot", [3; 32], [9; 32]),
        ] {
            assert!(matches!(
                machine.install_shared_batch(vec![BatchProgram::Linked {
                    code: literal_consumer(&other),
                    imports: vec![machine
                        .world_native_literal_import(&literal_witness, &address)
                        .unwrap()]
                }]),
                Err(ExecutionError::BatchSourceContract(_))
            ));
            assert_eq!(machine.residency().programs, before);
        }
        let value = permit(&mut table, &tree, scope, &independent, 1);
        let witness = machine
            .lookup_world_native_slot(&value, None)
            .unwrap()
            .unwrap();
        assert!(
            machine
                .world_native_literal_import(&witness, &value)
                .is_err(),
            "managed export cannot stand in for PACKAGE literal"
        );
        assert_eq!(
            witness.instance(),
            group,
            "address-only first demand still owns one physical PACKAGE choice"
        );
        let other = machine
            .install_shared_batch_with_leases(
                vec![BatchProgram::Linked {
                    code: package.clone(),
                    imports: vec![],
                }],
                vec![BatchLeaseRequest::new(
                    0,
                    package.request(value.domain(), ValueId(1)).unwrap(),
                )],
            )
            .unwrap();
        assert!(
            machine
                .lookup_world_native_slot(&value, Some(&other.leases[0]))
                .is_err(),
            "independently selected conflicting group is never overwritten"
        );
        assert_eq!(
            machine
                .lookup_world_native_slot(&value, None)
                .unwrap()
                .unwrap()
                .instance(),
            group
        );
        let root = machine
            .retain_world_native_export(&witness, &value)
            .unwrap();
        machine.validate_source_attachment(&root).unwrap();
        let NativeInstanceLease::Package(lease) = root.lease() else {
            panic!("PACKAGE export");
        };
        assert!(Arc::ptr_eq(lease.image().image(), package.image()));
        let root_handle = root.lease().handle();
        let foreign_scope = tree.mint_isolated();
        let rejected = table
            .register_source_instances_in_domains(&tree, foreign_scope, vec![root], &machine)
            .err()
            .unwrap();
        assert_eq!(
            machine
                .lookup_world_native_slot(&value, None)
                .unwrap()
                .unwrap()
                .instance(),
            group,
            "failed source admission leaves existing occupancy unchanged"
        );
        for root in rejected {
            assert!(machine.release(root.lease().handle()));
        }
        assert!(machine.handle_is_evaluated(root_handle).is_err());
        assert!(machine.release(other.leases[0].handle()));
        let held_marker = witness.marker.upgrade().unwrap();
        machine.detach_roots([group.program()]);
        assert!(
            witness.marker.upgrade().is_some(),
            "retained marker alone is not liveness authority"
        );
        assert!(
            matches!(machine.programs.attached(group.program()), Err(ExecutionError::DetachedProgram(id)) if id == group.program()),
            "metadata may remain while block roots are detached"
        );
        assert!(machine
            .validate_world_native_witness(&witness, &value)
            .is_err());
        assert!(machine
            .retain_world_native_export(&witness, &value)
            .is_err());
        assert!(machine
            .world_native_literal_import(&literal_witness, &address)
            .is_err());
        assert!(machine.native_domains.is_empty());
        drop(held_marker);
        machine.unpin(group.program());
        release_scope(&mut table, &mut machine, &mut tree, scope);
        release_scope(&mut table, &mut machine, &mut tree, foreign_scope);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn home_literal_slots_require_the_acquired_certificate_and_caller_domain() {
        let first = home_literal(b"same", home_owner(1), 3);
        let reissued = home_literal(b"same", home_owner(2), 3);
        let fragment = |image: &PreparedNativeCode| {
            let tidepool_repr::native_code::NativeCodeBody::Home(home) = image.code().body() else {
                panic!("HOME literal")
            };
            *home.fragment_sha256()
        };
        assert_eq!(fragment(&first), fragment(&reissued));
        assert_ne!(first.code().id(), reissued.code().id());

        let mut tree = ScopeTree::new();
        let left = tree.mint_isolated();
        let right = tree.mint_isolated();
        let mut table = BindingTable::new();
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        // Each coordinate differs from its neighbor by just one fact. Equal
        // code can share the first image across scopes, never its witnesses.
        let slots = [(left, &first), (right, &first), (right, &reissued)];
        let permits = slots.map(|(scope, image)| permit(&mut table, &tree, scope, image, 0));
        let installed = machine
            .install_shared_batch(
                slots
                    .iter()
                    .map(|(_, image)| BatchProgram::Linked {
                        code: Arc::clone(image),
                        imports: vec![],
                    })
                    .collect(),
            )
            .unwrap();
        for &program in &installed {
            machine.pin(program).unwrap();
        }
        let pairs = || {
            permits
                .iter()
                .cloned()
                .zip(installed.iter().copied().map(GroupInstanceId::from))
        };
        let crossed = machine
            .prepare_world_native_slot_publication(pairs().collect())
            .unwrap();
        assert!(
            crossed.admit(&mut table, &tree, left, vec![]).is_err(),
            "a single scope cannot publish another caller's literal permit"
        );
        for permit in &permits {
            assert!(machine
                .lookup_world_native_slot(permit, None)
                .unwrap()
                .is_none());
        }
        for scope in [left, right] {
            let selected = pairs()
                .zip(slots)
                .filter_map(|(row, (owner, _))| (owner == scope).then_some(row))
                .collect();
            machine
                .prepare_world_native_slot_publication(selected)
                .unwrap()
                .admit(&mut table, &tree, scope, vec![])
                .ok()
                .unwrap();
        }
        for (index, selected) in permits.iter().enumerate() {
            let witness = machine
                .lookup_world_native_slot(selected, None)
                .unwrap()
                .unwrap();
            assert_eq!(witness.instance().program(), installed[index]);
            for (candidate, permit) in permits.iter().enumerate() {
                assert_eq!(
                    machine
                        .world_native_literal_import(&witness, permit)
                        .is_ok(),
                    index == candidate
                );
            }
        }
        for program in installed {
            assert!(machine.unpin(program));
        }
        for scope in [left, right] {
            release_scope(&mut table, &mut machine, &mut tree, scope);
        }
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }

    #[test]
    fn home_literal_reuse_checks_original_producer_owner_ordinal_and_bytes() {
        let image = home_literal(b"home-literal", home_owner(1), 3);
        let mut machine = PreparedMachine::empty(PreparedMachineOptions {
            nursery_bytes: 4096,
        })
        .unwrap();
        let mut tree = ScopeTree::new();
        let scope = tree.mint_isolated();
        let mut table = BindingTable::new();
        let domain = table
            .native_domain_selection_in(&tree, scope)
            .unwrap()
            .current();
        let request = image.request(domain, ValueId(0)).unwrap();
        let permit = table.native_slot_permit_in(&tree, scope, &request).unwrap();
        let anonymous = machine
            .install_shared_batch(vec![BatchProgram::Standalone {
                image: image.image().clone(),
                imports: vec![],
            }])
            .unwrap()[0];
        assert!(
            machine
                .prepare_world_native_slot_publication(vec![(
                    permit.clone(),
                    GroupInstanceId::from(anonymous)
                )])
                .is_err(),
            "passing a known body image cannot assign a native graph to an anonymous installation"
        );
        let group = GroupInstanceId::from(
            machine
                .install_shared_batch(vec![BatchProgram::Linked {
                    code: Arc::clone(&image),
                    imports: vec![],
                }])
                .unwrap()[0],
        );
        machine.pin(group.program()).unwrap();
        let staged = machine
            .prepare_world_native_slot_publication(vec![(permit.clone(), group)])
            .unwrap();
        staged.admit(&mut table, &tree, scope, vec![]).ok().unwrap();
        let witness = machine
            .lookup_world_native_slot(&permit, None)
            .unwrap()
            .unwrap();
        let consumer = home_literal_consumer(&image);
        let installed = machine
            .install_shared_batch(vec![BatchProgram::Linked {
                code: consumer.clone(),
                imports: vec![machine
                    .world_native_literal_import(&witness, &permit)
                    .unwrap()],
            }])
            .unwrap()[0];
        let slot = &consumer.image().import_slots[0];
        assert!(consumer
            .image()
            .authenticated_source_literal(GlobalId(0))
            .is_some());
        assert_eq!(
            machine.programs.retained[&installed]
                .roots
                .read(slot.slot())
                .unwrap(),
            slot.literal().unwrap().storage().as_ptr() as u64
        );
        let before = machine.residency().programs;
        for other in [
            home_literal(b"home-literal", home_owner(2), 3),
            home_literal(b"home-literal", home_owner(1), 4),
            home_literal(b"changed", home_owner(1), 3),
        ] {
            assert!(machine.install_shared_batch(vec![BatchProgram::Linked { code: home_literal_consumer(&other), imports:vec![machine.world_native_literal_import(&witness,&permit).unwrap()] }]).is_err(),"equal bytes cannot replace original HOME producer owner or ordinal; equal owner cannot replace bytes");
            assert_eq!(machine.residency().programs, before);
            let other_request = other.request(domain, ValueId(0)).unwrap();
            let other_permit = table
                .native_slot_permit_in(&tree, scope, &other_request)
                .unwrap();
            assert!(
                machine
                    .lookup_world_native_slot(&other_permit, None)
                    .unwrap()
                    .is_none(),
                "different owner-derived code has no occupancy"
            );
        }
        assert!(matches!(
            image.request(domain, ValueId(999)),
            Err(ExecutionError::MissingEntry(ValueId(999)))
        ));
        let held = witness.marker.upgrade().unwrap();
        machine.detach_roots([group.program()]);
        assert!(machine
            .world_native_literal_import(&witness, &permit)
            .is_err());
        drop(held);
        machine.unpin(group.program());
        release_scope(&mut table, &mut machine, &mut tree, scope);
        machine.collect_major(machine.quiesce().unwrap()).unwrap();
        assert_eq!(machine.residency().programs, 0);
    }
}
