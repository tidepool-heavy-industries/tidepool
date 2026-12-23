//! Only acquired rows can change a live namespace. Assembly proposals carry
//! role constraints, and never supply the recorded native choices.

use super::*;

/// Completed output names the visible bindings. Only a role selection can
/// also withdraw a publication endorsement while keeping its Original.
#[derive(Clone, Copy)]
pub(super) enum ProjectionPurpose {
    OutputVisibility,
    IssuedRoles,
}

/// One persistent selection and its read indexes. Every update retains the
/// acquired row (including its publication and native choices) and projects
/// all scalar facts from that row. Forks share untouched paths.
#[derive(Clone, Debug, Default)]
pub(crate) struct SelectedCompilerRows {
    rows: imbl::OrdMap<ExactModuleIdentity, ResolvedCompilerRole>,
    projection: CompilerInputProjection,
    recorded: imbl::OrdMap<ExactModuleIdentity, RecordedCompilerRow>,
    home_units: Arc<imbl::OrdSet<String>>,
    publication_owners: imbl::OrdSet<ExactModuleIdentity>,
    unresolved_original_owners: imbl::OrdSet<ExactModuleIdentity>,
}

impl SelectedCompilerRows {
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    pub(super) fn from_admitted(
        rows: BTreeMap<ExactModuleIdentity, ResolvedCompilerRole>,
    ) -> Result<Self, CompileError> {
        let mut selected = Self::empty();
        for (owner, row) in rows {
            #[cfg(test)]
            type_query_work::census_row();
            selected.insert_incoming(owner, row)?;
        }
        Ok(selected)
    }

    pub(crate) fn admitted_roles(&self) -> AdmittedCompilerRoles<'_> {
        AdmittedCompilerRoles { selected: self }
    }

    pub(super) fn rows(&self) -> &imbl::OrdMap<ExactModuleIdentity, ResolvedCompilerRole> {
        &self.rows
    }

    pub(in crate::artifact_inventory) fn projection(&self) -> &CompilerInputProjection {
        &self.projection
    }

    pub(super) fn recorded(&self) -> &imbl::OrdMap<ExactModuleIdentity, RecordedCompilerRow> {
        &self.recorded
    }

    pub(super) fn home_units(&self) -> &Arc<imbl::OrdSet<String>> {
        &self.home_units
    }

    pub(super) fn publication_owners(&self) -> &imbl::OrdSet<ExactModuleIdentity> {
        &self.publication_owners
    }

    pub(super) fn unresolved_original_owners(&self) -> &imbl::OrdSet<ExactModuleIdentity> {
        &self.unresolved_original_owners
    }

    /// All issuers agree on the canonical interface of an existing owner.
    /// Installing another Original can change its choices, never that interface.
    pub(super) fn insert_incoming(
        &mut self,
        owner: ExactModuleIdentity,
        row: ResolvedCompilerRole,
    ) -> Result<(), CompileError> {
        let interface = row.interface();
        if interface.0.artifact != interface.1.descriptor.id
            || interface.1.descriptor.owner != owner
            || !interface.1.is_compiler_interface()
            || row.original().is_some_and(|(binding, entry)| {
                binding.artifact != entry.descriptor.id
                    || entry.descriptor.owner != owner
                    || !entry.is_native()
            })
        {
            return Err(failure("compiler row differs from its acquired owner"));
        }
        if let Some(prior) = self.rows.get(&owner) {
            if prior.interface().0.artifact != interface.0.artifact {
                return Err(admission_failure(ArtifactInventoryFailure::OwnerConflict {
                    owner,
                }));
            }
        } else if let ArtifactPayload::Canonical(canonical) = &interface.1.payload {
            for unit in canonical.home_units() {
                if !self.home_units.contains(unit) {
                    Arc::make_mut(&mut self.home_units).insert(unit.clone());
                }
            }
        }

        if row.publication().is_some() {
            self.publication_owners.insert(owner.clone());
        } else {
            self.publication_owners.remove(&owner);
        }
        if row.needs_native_policy() {
            self.unresolved_original_owners.insert(owner.clone());
        } else {
            self.unresolved_original_owners.remove(&owner);
        }
        self.recorded.insert(owner.clone(), row.recorded_row());
        self.projection
            .roles
            .insert(owner.clone(), row.assembly_role());
        self.rows.insert(owner, row);
        Ok(())
    }

    /// Apply only the edits to the acquired rows. An assembly role may
    /// narrow a selection but cannot issue a new binding or publication.
    pub(super) fn project(
        &self,
        projection: &CompilerInputProjection,
        purpose: ProjectionPurpose,
    ) -> Result<Self, CompileError> {
        use imbl::ordmap::DiffItem;

        let mut selected = self.clone();
        let mut removed = Vec::new();
        for edit in self.projection.roles.diff(&projection.roles) {
            match edit {
                DiffItem::Add(_, _) => {
                    return Err(failure("compiler output lacks its captured selected row"));
                }
                DiffItem::Remove(owner, _) => removed.push(owner),
                DiffItem::Update {
                    old: (_, prior),
                    new: (owner, role),
                } => {
                    if role.interface() != prior.interface()
                        || (role.original().is_some() && role.original() != prior.original())
                    {
                        return Err(failure(
                            "compiler output differs from its captured whole row",
                        ));
                    }
                    let row = &self.rows[owner];
                    let narrowed = match role {
                        CompilerInputRole::InterfaceOnly { .. } => {
                            ResolvedCompilerRole::from_issued_bindings(
                                row.interface().clone(),
                                None,
                            )
                        }
                        CompilerInputRole::ReusableOriginal { .. }
                            if matches!(purpose, ProjectionPurpose::OutputVisibility) =>
                        {
                            continue
                        }
                        _ => row.clone().with_issued_provenance(role)?,
                    };
                    selected.insert_incoming(owner.clone(), narrowed)?;
                }
            }
        }
        selected.remove_owners(removed);
        Ok(selected)
    }

    /// A removed row may be the last witness of a HOME unit, or share it
    /// with many retained interfaces. Recompute that union once per narrowing.
    pub(super) fn remove_owners<'a>(
        &mut self,
        owners: impl IntoIterator<Item = &'a ExactModuleIdentity>,
    ) {
        let mut removed_canonical = false;
        for owner in owners {
            if let Some(row) = self.rows.remove(owner) {
                removed_canonical |=
                    matches!(row.interface().1.payload, ArtifactPayload::Canonical(_));
                self.projection.roles.remove(owner);
                self.recorded.remove(owner);
                self.publication_owners.remove(owner);
                self.unresolved_original_owners.remove(owner);
            }
        }
        if removed_canonical {
            self.home_units = Arc::new(
                self.rows
                    .values()
                    .filter_map(|row| match &row.interface().1.payload {
                        ArtifactPayload::Canonical(interface) => Some(interface.home_units()),
                        _ => None,
                    })
                    .flatten()
                    .cloned()
                    .collect(),
            );
        }
    }

    pub(super) fn same_recorded_facts(&self, other: &Self) -> bool {
        self.home_units == other.home_units
            && self.rows.len() == other.rows.len()
            && self.rows.iter().all(|(owner, row)| {
                other
                    .rows
                    .get(owner)
                    .is_some_and(|other| row.same_recorded_facts(other))
            })
    }

    pub(super) fn get(&self, owner: &ExactModuleIdentity) -> Option<&ResolvedCompilerRole> {
        #[cfg(test)]
        type_query_work::lookup();
        self.rows.get(owner)
    }

    pub(super) fn iter(
        &self,
    ) -> impl Iterator<Item = (&ExactModuleIdentity, &ResolvedCompilerRole)> {
        self.rows.iter().inspect(|_| {
            #[cfg(test)]
            type_query_work::iterated_row();
        })
    }

    pub(super) fn values(&self) -> impl Iterator<Item = &ResolvedCompilerRole> {
        self.iter().map(|(_, row)| row)
    }

    pub(super) fn compiler_entries(
        &self,
    ) -> impl Iterator<Item = (&ExactModuleIdentity, &Arc<ArtifactEntry>)> {
        self.iter()
            .map(|(owner, row)| (owner, &row.compiler_binding().1))
    }

    pub(super) fn metadata(&self, artifacts: &ArtifactView) -> CompilerArtifactMetadata {
        CompilerArtifactMetadata {
            entries: self
                .compiler_entries()
                .map(|(owner, entry)| (owner.clone(), Arc::clone(entry)))
                .collect(),
            retained: artifacts.metadata_snapshot(),
        }
    }

    pub(super) fn validate_dependencies(&self) -> Result<(), CompileError> {
        validate_requirements(
            self.compiler_entries().map(|(_, entry)| entry.as_ref()),
            |owner| self.get(owner).map(|row| row.interface().1.as_ref()),
        )
    }
}

impl std::ops::Index<&ExactModuleIdentity> for SelectedCompilerRows {
    type Output = ResolvedCompilerRole;

    fn index(&self, owner: &ExactModuleIdentity) -> &Self::Output {
        self.get(owner).expect("admitted compiler role")
    }
}

/// An explicit empty selection withholds every group. Each selected ordinal
/// carries one binding and the evidence from that same choice.
#[derive(Clone, Debug)]
pub(crate) struct IssuedNativeChoices {
    selected: imbl::OrdMap<u32, SelectedNativeGroup>,
    // Durable facts can outlive the acquired inputs that supplied them.
    recorded: imbl::OrdMap<u32, RecordedNativeGroup>,
}

impl IssuedNativeChoices {
    pub(super) fn issue(
        custody: &ViewLease,
        interface: ArtifactBinding,
        original: &AcquiredCompilerBinding,
        groups: impl IntoIterator<Item = Result<SelectedNativeGroup, CompileError>>,
    ) -> Result<Self, CompileError> {
        let mut selected = imbl::OrdMap::<u32, SelectedNativeGroup>::new();
        let mut recorded = imbl::OrdMap::new();
        for group in groups {
            let group = group?;
            let binding = group.binding();
            if binding.binding.artifact() != original.0.artifact {
                return Err(failure("input decision group differs from its original"));
            }
            native_availability::validate_input_carrier(custody, binding, original.0, interface)?;
            if let Some(acquired) = group.acquired() {
                if !acquired
                    .offer()
                    .original_acquisition()
                    .same_issuing_authority(&original.1)
                {
                    return Err(failure(
                        "selected original closure crossed acquired output owners",
                    ));
                }
            }
            if let Some(prior) = selected.get(&binding.original_ordinal) {
                if !prior.same_acquisition(&group) {
                    return Err(admission_failure(
                        ArtifactInventoryFailure::BindingAmbiguity {
                            artifact: original.0.artifact,
                        },
                    ));
                }
            } else {
                recorded.insert(binding.original_ordinal, group.recorded()?);
                selected.insert(binding.original_ordinal, group);
            }
        }
        Ok(Self { selected, recorded })
    }

    pub(crate) fn binding(&self, ordinal: u32) -> Option<NativeGroupBinding> {
        self.selected(ordinal).map(SelectedNativeGroup::binding)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&u32, &SelectedNativeGroup)> {
        self.selected.iter()
    }

    pub(in crate::artifact_inventory) fn selected(
        &self,
        ordinal: u32,
    ) -> Option<&SelectedNativeGroup> {
        self.selected.get(&ordinal)
    }

    pub(crate) fn bindings(&self) -> impl Iterator<Item = NativeGroupBinding> + '_ {
        self.selected.values().map(SelectedNativeGroup::binding)
    }

    pub(crate) fn recorded(&self) -> imbl::OrdMap<u32, RecordedNativeGroup> {
        self.recorded.clone()
    }

    pub(super) fn same_acquisitions(&self, other: &Self) -> bool {
        self.selected.len() == other.selected.len()
            && self
                .selected
                .values()
                .zip(other.selected.values())
                .all(|(a, b)| a.same_acquisition(b))
    }
}

#[cfg(test)]
impl CompilerSourceSupport {
    /// Keep the binding, permissions and broader custody fixed while removing
    /// exactly one selection's grant. Exercise the real live-to-recorded path.
    pub(crate) fn fixture_without_selected_offer(
        &self,
        owner: &ExactModuleIdentity,
        binding: NativeGroupBinding,
    ) -> Self {
        let role = &self.selected[owner];
        let InputNativeDecision::IssuedChoices(choices) = role.native_decision() else {
            panic!("fixture requires an issued choice")
        };
        assert!(choices
            .selected(binding.original_ordinal)
            .and_then(SelectedNativeGroup::acquired)
            .is_some_and(|choice| choice.binding() == binding));
        let replacement = role
            .clone()
            .with_native_choices(
                &self.artifacts.lease,
                choices.selected.values().map(|choice| {
                    Ok(if choice.binding() == binding {
                        SelectedNativeGroup::Missing(binding)
                    } else {
                        choice.clone()
                    })
                }),
            )
            .unwrap();
        let mut draft = self.reopen();
        Arc::make_mut(&mut draft.selected)
            .insert_incoming(owner.clone(), replacement)
            .unwrap();
        draft.close().unwrap()
    }

    /// Recompute the projections from the acquired payloads and groups.
    /// Reading the cached projections to build the oracle would mask drift.
    pub(crate) fn assert_selected_indexes(&self) {
        let selected = &self.selected;
        let mut homes = BTreeSet::<&String>::new();
        let mut published = BTreeSet::new();
        let mut pending = BTreeSet::new();
        assert!(selected.rows.keys().eq(selected.projection.roles.keys()));
        assert!(selected.rows.keys().eq(selected.recorded.keys()));
        assert_eq!(&selected.recorded, self.recorded_rows());
        for (owner, row) in &selected.rows {
            let role = &selected.projection.roles[owner];
            let record = &selected.recorded[owner];
            let (_, interface) = row.interface();
            assert_eq!(owner, &interface.descriptor.owner);
            assert_eq!(role.interface(), interface.descriptor.id);
            assert_eq!(record.interface(), interface.descriptor.id);
            if let ArtifactPayload::Canonical(canonical) = &interface.payload {
                homes.extend(canonical.home_units());
            }
            let original = row.original().map(|(_, entry)| entry.descriptor.id);
            assert_eq!(role.original(), original);
            assert_eq!(record.original(), original);
            let publication = row.publication().map(|birth| &birth.facts);
            assert_eq!(record.publication(), publication);
            match (role, publication) {
                (
                    CompilerInputRole::PublishedSourceOriginal {
                        source_revision,
                        original_input_identity,
                        selection,
                        selection_sha256,
                        native_authority,
                        ..
                    },
                    Some(birth),
                ) => {
                    published.insert(owner);
                    assert_eq!(source_revision, &birth.source_revision);
                    assert_eq!(original_input_identity, &birth.original_input_identity);
                    assert_eq!(selection_sha256, &birth.selection_sha256);
                    assert_eq!(selection.snapshot(), birth.selection.snapshot());
                    assert_eq!(native_authority.facts(), &birth.native_facts);
                }
                (
                    CompilerInputRole::InterfaceOnly { .. }
                    | CompilerInputRole::ReusableOriginal { .. },
                    None,
                ) => {}
                _ => panic!("publication drift for {owner:?}"),
            }
            match (&row.0, record.native_choices()) {
                (SelectedCompilerRow::InterfaceOnly { .. }, None) => {}
                (
                    SelectedCompilerRow::Original {
                        native_choice: InputNativeDecision::UnissuedPolicy,
                        ..
                    },
                    Some(RecordedNativeChoices::Unissued),
                ) => {
                    pending.insert(owner);
                }
                (
                    SelectedCompilerRow::Original {
                        native_choice: InputNativeDecision::IssuedChoices(choices),
                        ..
                    },
                    Some(RecordedNativeChoices::Issued { groups }),
                ) => {
                    assert_eq!(groups.len(), choices.selected.len());
                    for (ordinal, group) in &choices.selected {
                        assert_eq!(group.binding().original_ordinal, *ordinal);
                        assert_eq!(group.binding(), groups[ordinal].binding());
                        match (group, &groups[ordinal]) {
                            (
                                SelectedNativeGroup::Acquired(live),
                                RecordedNativeGroup::Acquired(record),
                            ) => assert_eq!(
                                live.offer().snapshot_facts().identity().unwrap(),
                                record.offer
                            ),
                            (SelectedNativeGroup::Missing(_), RecordedNativeGroup::Missing(_)) => {}
                            _ => panic!("selected issuer drift for {owner:?} at {ordinal}"),
                        }
                    }
                }
                _ => panic!("native decision drift for {owner:?}"),
            }
        }
        assert!(selected.home_units.iter().eq(homes));
        assert!(selected.publication_owners.iter().eq(published));
        assert!(selected.unresolved_original_owners.iter().eq(pending));
    }
}
