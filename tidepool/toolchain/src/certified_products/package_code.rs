//! Immutable package products admitted from one completed compiler output.
//! Structural group parsing alone never grants package execution authority.

use super::*;
use tidepool_repr::execution_schema::{PackageCodeOwner, PackageGroupCode};

fn parse_code(
    bytes: &[u8],
    operation: &InventoryOperation,
) -> CertResult<(PackageGroupCode, usize)> {
    let (value, envelope_work) = operation.decode_value_with_work(
        bytes,
        COMPILER_RECEIPT_BYTES_LIMIT.min(operation.limits().max_module_bytes),
    )?;
    let packet = sized(&value, 3)?;
    if string(&packet[0])? != "TPPACKAGEGROUP1" {
        return Err(CertificationError::Receipt("package code envelope version"));
    }
    let fields = sized(&packet[1], 6)?;
    let raw = |value: &Value| -> CertResult<[u8; 32]> {
        let Value::Bytes(bytes) = value else {
            return Err(CertificationError::Receipt("package code owner digest"));
        };
        bytes
            .as_slice()
            .try_into()
            .map_err(|_| CertificationError::Receipt("package code owner digest"))
    };
    let owner = PackageCodeOwner {
        unit: string(&fields[0])?.to_owned(),
        module: string(&fields[1])?.to_owned(),
        compiler_sha256: raw(&fields[2])?,
        profile_sha256: raw(&fields[3])?,
        interface_sha256: raw(&fields[4])?,
        defining_version_sha256: raw(&fields[5])?,
    };
    if [
        owner.compiler_sha256,
        owner.profile_sha256,
        owner.interface_sha256,
        owner.defining_version_sha256,
    ]
    .contains(&[0; 32])
    {
        return Err(CertificationError::Mismatch(
            "package code defining provenance",
        ));
    }
    let Value::Bytes(group) = &packet[2] else {
        return Err(CertificationError::Receipt("package code group bytes"));
    };
    let requirements = crate::prepared_artifact::production_requirements()?;
    let (group, group_work) = operation.parse_projected_group_with_work(group, &requirements)?;
    Ok((
        PackageGroupCode::admit(owner, group)?,
        envelope_work + group_work,
    ))
}

/// Content-addressed package storage, separate from HOME/interface certificates.
/// The exact selected graph authenticates the artifact identity on restoration.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPackageCodeRef {
    pub version: u8,
    pub unit: String,
    pub module: String,
    pub producer_sha256: [u8; 32],
    pub profile_sha256: [u8; 32],
    pub defining_version_sha256: [u8; 32],
    pub product_sha256: [u8; 32],
    pub envelope_path: PathBuf,
    pub envelope_sha256: [u8; 32],
    pub defining_interface: RecoveryPackageInterfaceRef,
    pub import_interfaces: Vec<RecoveryPackageInterfaceRef>,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPackageInterfaceRef {
    pub unit: String,
    pub module: String,
    pub path: PathBuf,
    pub sha256: [u8; 32],
}

fn envelope_path(sha: &[u8; 32]) -> PathBuf {
    PathBuf::from("package-code").join(format!("{}.cbor", hex(sha)))
}

fn interface_path(sha: &[u8; 32]) -> PathBuf {
    PathBuf::from("package-code").join(format!("{}.hi", hex(sha)))
}

/// The exact interface body captured by the same completed package producer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CertifiedPackageInterface {
    unit: String,
    module: String,
    sha256: [u8; 32],
    bytes: Arc<[u8]>,
}

impl CertifiedPackageInterface {
    pub fn unit(&self) -> &str {
        &self.unit
    }
    pub fn module(&self) -> &str {
        &self.module
    }
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.bytes
    }

    #[cfg(test)]
    pub(crate) fn assert_world_pin(
        program: &crate::compiler_world::CheckedWorldCellProgram,
        owner: &(String, String),
        witness: &PackageInterfaceWitness,
        captured: &Arc<[u8]>,
    ) {
        use crate::recovery_artifacts::RecoveryArtifactError;
        let output = crate::artifacts::invocation_output::CapturedNativeOutput::from_world(program);
        let issue = |witness: &PackageInterfaceWitness| {
            let mut validation =
                PackageInterfaceValidation::with_inventory(Arc::clone(output.operation()));
            let before = output.operation().work_usage().unwrap().0;
            let token =
                Self::from_native_output(&output, &owner.0, &owner.1, witness, &mut validation);
            assert!(output.operation().work_usage().unwrap().0 - before >= captured.len());
            assert_eq!(validation.work().hash_bytes, 0);
            token
        };
        let token = issue(witness).unwrap();
        assert!(Arc::ptr_eq(token.bytes(), captured));
        let mut crossed = witness.clone();
        crossed.sha256[0] ^= 1;
        assert!(matches!(
            issue(&crossed),
            Err(CertificationError::CapturedModulePayload(
                RecoveryArtifactError::DigestMismatch(path)
            )) if path == witness.selected_path
        ));
    }

    fn from_native_output(
        program: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
        unit: &str,
        module: &str,
        witness: &PackageInterfaceWitness,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Arc<Self>> {
        let relative = witness
            .selected_path
            .strip_prefix(program.directory())
            .map_err(|_| {
                CertificationError::Mismatch("package interface is outside completed output")
            })?;
        if relative.as_os_str().is_empty()
            || relative
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(CertificationError::Mismatch(
                "package interface output path",
            ));
        }
        let file = program
            .file(relative)
            .map_err(|error| CertificationError::OriginalClosure(Box::new(error)))?;
        let bytes = validation
            .verify_captured_file(
                &witness.selected_path,
                &program.physical_directory().join(relative),
                &witness.sha256,
                file,
            )
            .map_err(package_validation_error)?;
        validation.inventory.reserve::<Self>(1)?;
        validation
            .inventory
            .charge(unit.len().saturating_add(module.len()))?;
        Ok(Arc::new(Self {
            unit: unit.to_owned(),
            module: module.to_owned(),
            sha256: witness.sha256,
            bytes: Arc::clone(bytes),
        }))
    }
}

/// Immutable package interface custody. Selection only narrows this owner's
/// actual captured tokens; it never grants compiler or executable authority.
#[derive(Clone, Debug)]
pub(crate) struct PackageInterfaceCustody {
    interfaces: Arc<BTreeMap<(String, String), Arc<CertifiedPackageInterface>>>,
}

impl PackageInterfaceCustody {
    /// Independent recovery/candidate admission keeps its current selected-path
    /// authentication. Completed output uses `from_native_output` instead.
    pub(super) fn capture_verified_packages(
        packages: &BTreeMap<(String, String), PackageInterfaceWitness>,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Self> {
        let mut interfaces = BTreeMap::new();
        for (owner, witness) in packages {
            verify_package_interface(validation, witness)?;
            let bytes = validation
                .capture_owned_package_interface(&witness.selected_path, &witness.sha256)
                .map_err(package_validation_error)?;
            validation
                .inventory
                .reserve::<CertifiedPackageInterface>(1)?;
            validation
                .inventory
                .reserve::<((String, String), Arc<CertifiedPackageInterface>)>(1)?;
            validation.inventory.charge(
                owner
                    .0
                    .len()
                    .saturating_add(owner.1.len())
                    .saturating_mul(2),
            )?;
            interfaces.insert(
                owner.clone(),
                Arc::new(CertifiedPackageInterface {
                    unit: owner.0.clone(),
                    module: owner.1.clone(),
                    sha256: witness.sha256,
                    bytes,
                }),
            );
        }
        Ok(Self {
            interfaces: Arc::new(interfaces),
        })
    }

    pub(crate) fn from_native_output(
        output: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
        receipt: &CertifiedReceipt,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Self> {
        if !Arc::ptr_eq(output.operation(), &validation.inventory) {
            return Err(CertificationError::Mismatch(
                "package interface inventory owner",
            ));
        }
        let mut interfaces = BTreeMap::new();
        for ((unit, module), witness) in &receipt.packages {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            let token = CertifiedPackageInterface::from_native_output(
                output, unit, module, witness, validation,
            )?;
            validation
                .inventory
                .reserve::<((String, String), Arc<CertifiedPackageInterface>)>(1)?;
            validation
                .inventory
                .charge(unit.len().saturating_add(module.len()))?;
            interfaces.insert((unit.clone(), module.clone()), token);
        }
        Ok(Self {
            interfaces: Arc::new(interfaces),
        })
    }

    pub(crate) fn get(&self, owner: &(String, String)) -> Option<&Arc<CertifiedPackageInterface>> {
        self.interfaces.get(owner)
    }

    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<Item = (&(String, String), &Arc<CertifiedPackageInterface>)> {
        self.interfaces.iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.interfaces.is_empty()
    }

    pub(super) fn bind_witness(
        &self,
        owner: &(String, String),
        witness: &PackageInterfaceWitness,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<()> {
        let token = self
            .interfaces
            .get(owner)
            .filter(|token| token.sha256() == &witness.sha256)
            .ok_or(CertificationError::Mismatch(
                "package interface witness custody",
            ))?;
        validation
            .register_package_interface(&witness.selected_path, token)
            .map_err(package_validation_error)
    }

    pub(super) fn bind_witnesses(
        &self,
        witnesses: &BTreeMap<(String, String), PackageInterfaceWitness>,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<()> {
        for (owner, witness) in witnesses {
            self.bind_witness(owner, witness, validation)?;
        }
        Ok(())
    }

    pub(crate) fn matches_references(&self, references: &[RecoveryPackageInterfaceRef]) -> bool {
        self.interfaces.len() == references.len()
            && self
                .interfaces
                .iter()
                .zip(references)
                .all(|((owner, token), reference)| {
                    (&reference.unit, &reference.module) == (&owner.0, &owner.1)
                        && reference.sha256 == *token.sha256()
                        && reference.path == interface_path(token.sha256())
                })
    }

    pub(crate) fn materialize(
        &self,
        root: &Path,
        mode: crate::recovery_artifacts::MaterializationMode,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Vec<RecoveryPackageInterfaceRef>> {
        crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
        if self.interfaces.is_empty() {
            return Ok(Vec::new());
        }
        use crate::recovery_artifacts::materialize_copy_with_validation;
        std::fs::create_dir_all(root.join("package-code"))
            .map_err(|error| package_validation_error(error.into()))?;
        let mut references = Vec::new();
        for ((unit, module), token) in self.interfaces.iter() {
            let path = interface_path(token.sha256());
            materialize_copy_with_validation(
                &root.join(&path),
                token.bytes(),
                token.sha256(),
                mode,
                validation,
            )
            .map_err(package_validation_error)?;
            validation
                .inventory
                .reserve::<RecoveryPackageInterfaceRef>(1)?;
            validation
                .inventory
                .charge(unit.len().saturating_add(module.len()))?;
            references.push(RecoveryPackageInterfaceRef {
                unit: unit.clone(),
                module: module.clone(),
                path,
                sha256: *token.sha256(),
            });
        }
        Ok(references)
    }

    pub(crate) fn restore(
        root: &Path,
        references: &[RecoveryPackageInterfaceRef],
        expected: &BTreeMap<(String, String), [u8; 32]>,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Self> {
        if references.len() != expected.len()
            || !expected
                .iter()
                .zip(references)
                .all(|((owner, seal), reference)| {
                    (&reference.unit, &reference.module) == (&owner.0, &owner.1)
                        && &reference.sha256 == seal
                        && reference.path == interface_path(seal)
                })
        {
            return Err(CertificationError::Mismatch(
                "package interface recovery obligations",
            ));
        }
        let mut interfaces = BTreeMap::new();
        for reference in references {
            let physical = crate::recovery_artifacts::resolve_owned(root, &reference.path)
                .map_err(package_validation_error)?;
            let bytes = validation
                .capture_owned_package_interface(&physical, &reference.sha256)
                .map_err(package_validation_error)?;
            validation
                .inventory
                .reserve::<CertifiedPackageInterface>(1)?;
            validation
                .inventory
                .charge(reference.unit.len().saturating_add(reference.module.len()))?;
            let token = Arc::new(CertifiedPackageInterface {
                unit: reference.unit.clone(),
                module: reference.module.clone(),
                sha256: reference.sha256,
                bytes,
            });
            validation
                .inventory
                .reserve::<((String, String), Arc<CertifiedPackageInterface>)>(1)?;
            validation
                .inventory
                .charge(reference.unit.len().saturating_add(reference.module.len()))?;
            interfaces.insert((reference.unit.clone(), reference.module.clone()), token);
        }
        Ok(Self {
            interfaces: Arc::new(interfaces),
        })
    }

    /// Verify a complete native delivery. Direct import roots are authenticated
    /// separately and can name different modules (for example a reexport).
    pub(super) fn check_seals(
        &self,
        expected: &BTreeMap<(String, String), [u8; 32]>,
    ) -> CertResult<()> {
        if self.interfaces.len() != expected.len() {
            return Err(CertificationError::Mismatch(
                "package interface custody roster",
            ));
        }
        for ((owner, token), (key, digest)) in self.interfaces.iter().zip(expected) {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            if owner != key || token.sha256() != digest {
                return Err(CertificationError::Mismatch(
                    "package interface witness custody",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn select(
        &self,
        expected: &BTreeMap<(String, String), [u8; 32]>,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Self> {
        if self.interfaces.len() == expected.len() {
            self.check_seals(expected)?;
            return Ok(self.clone());
        }
        let mut interfaces = BTreeMap::new();
        for (owner, seal) in expected {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            let (unit, module) = owner;
            let token = self
                .interfaces
                .get(owner)
                .filter(|token| token.sha256() == seal)
                .ok_or(CertificationError::Mismatch(
                    "required captured package interface",
                ))?;
            validation
                .inventory
                .reserve::<((String, String), Arc<CertifiedPackageInterface>)>(1)?;
            validation
                .inventory
                .charge(unit.len().saturating_add(module.len()))?;
            interfaces.insert((unit.clone(), module.clone()), Arc::clone(token));
        }
        Ok(Self {
            interfaces: Arc::new(interfaces),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ParsedPackageBody {
    code: PackageGroupCode,
    bytes: Arc<[u8]>,
    // Authenticated by the issuer before retaining these immutable bytes.
    envelope_sha256: [u8; 32],
    parse_work: usize,
}

impl ParsedPackageBody {
    // Only World can supply a prior parse, from the same pinned generation
    // (requirements and limits) that supplied these immutable file bytes.
    fn from_output(
        bytes: &Arc<[u8]>,
        digest: [u8; 32],
        prior: Option<&Self>,
        operation: &InventoryOperation,
    ) -> CertResult<Self> {
        operation.charge(bytes.len())?;
        if let Some(body) = prior {
            if !Arc::ptr_eq(bytes, &body.bytes) || digest != body.envelope_sha256 {
                return Err(CertificationError::Mismatch("package code output digest"));
            }
            operation.charge(body.parse_work)?;
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::WorldPackageBodyReuse,
                1,
            );
            return Ok(body.clone());
        }
        if sha(bytes) != digest {
            return Err(CertificationError::Mismatch("package code output digest"));
        }
        let (code, parse_work) = parse_code(bytes, operation)?;
        Ok(Self {
            code,
            bytes: Arc::clone(bytes),
            envelope_sha256: digest,
            parse_work,
        })
    }

    // The file index already pays for the envelope. Charge parsed storage
    // conservatively as all decode work, plus body and Arc counters.
    pub(crate) fn retention_cost(&self) -> usize {
        self.parse_work
            .saturating_add(std::mem::size_of::<(Self, [usize; 2])>())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CertifiedPackageCodeProduct {
    body: ParsedPackageBody,
    product_sha256: [u8; 32],
    descriptor: crate::artifact_inventory::ArtifactDescriptor,
    // Positional provenance for the same code.globals(), not a namespace map.
    import_interfaces: Arc<[[u8; 32]]>,
    defining_interface: Arc<CertifiedPackageInterface>,
    import_interface_witnesses: Arc<[Arc<CertifiedPackageInterface>]>,
}

impl CertifiedPackageCodeProduct {
    pub(crate) fn parsed_body(&self) -> &ParsedPackageBody {
        &self.body
    }

    pub(crate) fn materialize(
        &self,
        root: &Path,
        mode: crate::recovery_artifacts::MaterializationMode,
        validation: &mut PackageInterfaceValidation,
    ) -> Result<RecoveryPackageCodeRef, crate::recovery_artifacts::RecoveryArtifactError> {
        use crate::recovery_artifacts::materialize_copy_with_validation as write;
        std::fs::create_dir_all(root.join("package-code"))?;
        let envelope_sha256 = self.body.envelope_sha256;
        let envelope_path = envelope_path(&envelope_sha256);
        write(
            &root.join(&envelope_path),
            &self.body.bytes,
            &envelope_sha256,
            mode,
            validation,
        )?;
        let mut materialize_interface = |interface: &CertifiedPackageInterface| {
            let path = interface_path(&interface.sha256);
            write(
                &root.join(&path),
                &interface.bytes,
                &interface.sha256,
                mode,
                validation,
            )?;
            Ok::<_, crate::recovery_artifacts::RecoveryArtifactError>(RecoveryPackageInterfaceRef {
                unit: interface.unit.clone(),
                module: interface.module.clone(),
                path,
                sha256: interface.sha256,
            })
        };
        let defining_interface = materialize_interface(&self.defining_interface)?;
        let import_interfaces = self
            .import_interface_witnesses
            .iter()
            .map(|interface| materialize_interface(interface))
            .collect::<Result<_, _>>()?;
        let owner = self.body.code.owner();
        Ok(RecoveryPackageCodeRef {
            version: 1,
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            producer_sha256: owner.compiler_sha256,
            profile_sha256: owner.profile_sha256,
            defining_version_sha256: owner.defining_version_sha256,
            product_sha256: self.product_sha256,
            envelope_path,
            envelope_sha256,
            defining_interface,
            import_interfaces,
        })
    }

    /// Restore custody from explicit, versioned references. It does not select
    /// executable roots or restore compiler roles; the exact graph does that.
    pub(crate) fn restore(
        root: &Path,
        reference: &RecoveryPackageCodeRef,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Arc<Self>> {
        use crate::recovery_artifacts::{read_checked, resolve_owned};
        let invalid = || CertificationError::Mismatch("package code recovery reference");
        if reference.version != 1
            || reference.envelope_path != envelope_path(&reference.envelope_sha256)
        {
            return Err(invalid());
        }
        let read =
            |relative: &Path, sha: &[u8; 32], validation: &mut PackageInterfaceValidation| {
                let path = resolve_owned(root, relative)
                    .map_err(CertificationError::CapturedModulePayload)?;
                read_checked(
                    &path,
                    sha,
                    validation.inventory.limits().max_module_bytes as u64,
                    validation,
                )
                .map(Arc::<[u8]>::from)
                .map_err(CertificationError::CapturedModulePayload)
            };
        let bytes = read(
            &reference.envelope_path,
            &reference.envelope_sha256,
            validation,
        )?;
        let (code, parse_work) = parse_code(&bytes, &validation.inventory)?;
        let owner = code.owner();
        if owner.unit != reference.unit
            || owner.module != reference.module
            || owner.compiler_sha256 != reference.producer_sha256
            || owner.profile_sha256 != reference.profile_sha256
            || owner.defining_version_sha256 != reference.defining_version_sha256
            || reference.import_interfaces.len() != code.globals().len()
        {
            return Err(invalid());
        }
        validation
            .inventory
            .reserve::<Arc<CertifiedPackageInterface>>(code.globals().len())?;
        validation
            .inventory
            .reserve::<[u8; 32]>(code.globals().len())?;
        validation.inventory.reserve::<Self>(1)?;
        let mut read_interface = |reference: &RecoveryPackageInterfaceRef| -> CertResult<Arc<CertifiedPackageInterface>> {
            if reference.unit.is_empty() || reference.module.is_empty()
                || reference.sha256 == [0; 32] || reference.path != interface_path(&reference.sha256) {
                return Err(invalid());
            }
            let bytes = read(&reference.path, &reference.sha256, validation)?;
            validation.inventory.reserve::<CertifiedPackageInterface>(1)?;
            validation.inventory.charge(reference.unit.len() + reference.module.len())?;
            Ok(Arc::new(CertifiedPackageInterface {
                unit: reference.unit.clone(), module: reference.module.clone(),
                sha256: reference.sha256, bytes,
            }))
        };
        let defining_interface = read_interface(&reference.defining_interface)?;
        if defining_interface.unit != owner.unit
            || defining_interface.module != owner.module
            || defining_interface.sha256 != owner.interface_sha256
        {
            return Err(invalid());
        }
        let import_interface_witnesses = reference
            .import_interfaces
            .iter()
            .map(&mut read_interface)
            .collect::<CertResult<Vec<_>>>()?;
        let mut identity = Sha256::new();
        identity.update(b"tidepool.package-code-product.v1\0");
        identity.update(reference.envelope_sha256);
        let mut import_interfaces = Vec::with_capacity(code.globals().len());
        for (global, interface) in code.globals().iter().zip(&import_interface_witnesses) {
            if global.identity.unit != interface.unit || global.identity.module != interface.module
            {
                return Err(invalid());
            }
            identity.update(interface.sha256);
            import_interfaces.push(interface.sha256);
        }
        let product_sha256: [u8; 32] = identity.finalize().into();
        if product_sha256 != reference.product_sha256 {
            return Err(invalid());
        }
        validation
            .inventory
            .charge(owner.unit.len().saturating_add(owner.module.len()))?;
        let descriptor = crate::artifact_inventory::ArtifactDescriptor::package_code(
            &owner.unit,
            &owner.module,
            owner.compiler_sha256,
            owner.interface_sha256,
            product_sha256,
            import_interfaces.iter().copied(),
        );
        Ok(Arc::new(Self {
            body: ParsedPackageBody {
                code,
                bytes,
                envelope_sha256: reference.envelope_sha256,
                parse_work,
            },
            product_sha256,
            descriptor,
            import_interfaces: import_interfaces.into(),
            defining_interface,
            import_interface_witnesses: import_interface_witnesses.into(),
        }))
    }

    pub fn defining_interface(&self) -> &Arc<CertifiedPackageInterface> {
        &self.defining_interface
    }
    pub fn import_interface_witnesses(&self) -> &[Arc<CertifiedPackageInterface>] {
        &self.import_interface_witnesses
    }

    pub fn code(&self) -> &PackageGroupCode {
        &self.body.code
    }
    pub fn bytes(&self) -> &Arc<[u8]> {
        &self.body.bytes
    }
    pub fn product_sha256(&self) -> &[u8; 32] {
        &self.product_sha256
    }
    pub fn envelope_sha256(&self) -> &[u8; 32] {
        &self.body.envelope_sha256
    }
    pub(crate) fn descriptor(&self) -> &crate::artifact_inventory::ArtifactDescriptor {
        &self.descriptor
    }
    pub(crate) fn artifact_id(&self) -> crate::artifact_inventory::ArtifactId {
        self.descriptor.id
    }
    pub fn import_interfaces(&self) -> &[[u8; 32]] {
        &self.import_interfaces
    }

    /// Authored package payload with real certified-interface structure but
    /// no completed compiler output. Tests of derived state may build this
    /// value directly; only `from_native_outputs` and `restore` grant custody.
    #[cfg(test)]
    pub(crate) fn package_code_fixture(unit: &str, module: &str, seed: u8) -> Arc<Self> {
        let mut wire = tidepool_repr::execution_schema::testing::wire_program();
        for group in &mut wire.bindings {
            let tops: &mut [_] = match group {
                tidepool_repr::execution_schema::Group::NonRecursive(top) => {
                    std::slice::from_mut(top)
                }
                tidepool_repr::execution_schema::Group::Recursive(tops) => tops.as_mut_slice(),
            };
            for top in tops {
                top.identity.unit = unit.to_owned();
                top.identity.module = module.to_owned();
            }
        }
        let owner = PackageCodeOwner {
            unit: unit.to_owned(),
            module: module.to_owned(),
            compiler_sha256: [seed; 32],
            profile_sha256: [seed.wrapping_add(1); 32],
            interface_sha256: [seed.wrapping_add(2); 32],
            defining_version_sha256: [seed.wrapping_add(3); 32],
        };
        let group = tidepool_repr::execution_schema::testing::projected_group(wire, 11)
            .expect("authored projected group fixture");
        let code =
            PackageGroupCode::admit(owner.clone(), group).expect("authored package code fixture");
        let envelope_sha256 = [seed.wrapping_add(4); 32];
        let mut identity = Sha256::new();
        identity.update(b"tidepool.package-code-product.v1\0");
        identity.update(envelope_sha256);
        let product_sha256: [u8; 32] = identity.finalize().into();
        let descriptor = crate::artifact_inventory::ArtifactDescriptor::package_code(
            &owner.unit,
            &owner.module,
            owner.compiler_sha256,
            owner.interface_sha256,
            product_sha256,
            std::iter::empty(),
        );
        let defining_interface = Arc::new(CertifiedPackageInterface {
            unit: owner.unit.clone(),
            module: owner.module.clone(),
            sha256: owner.interface_sha256,
            bytes: Arc::from([]),
        });
        Arc::new(Self {
            body: ParsedPackageBody {
                code,
                bytes: Arc::from([]),
                envelope_sha256,
                parse_work: 0,
            },
            product_sha256,
            descriptor,
            import_interfaces: Arc::from([]),
            defining_interface,
            import_interface_witnesses: Arc::from([]),
        })
    }

    pub(crate) fn check_link_provenance(
        &self,
        output: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
    ) -> CertResult<()> {
        let owner = self.code().owner();
        if &owner.compiler_sha256 != output.producer_sha256()
            || &owner.profile_sha256 != output.profile_sha256()
        {
            return Err(CertificationError::Mismatch(
                "package linkage differs from actual target compiler/profile",
            ));
        }
        Ok(())
    }

    /// Only an actual checked output can issue fresh package code. The worker
    /// declaration names captured bytes, while the captured native output supplies compiler
    /// and profile authority and the receipt supplies checked interface seals.
    pub(crate) fn from_native_outputs(
        program: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
        relative_prefix: &Path,
        receipt: &CertifiedReceipt,
        interfaces: &PackageInterfaceCustody,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<IssuedProducts> {
        if !Arc::ptr_eq(program.operation(), &validation.inventory)
            || relative_prefix.is_absolute()
            || relative_prefix
                .components()
                .any(|part| !matches!(part, std::path::Component::Normal(_)))
        {
            return Err(CertificationError::Mismatch("package code output owner"));
        }
        validation
            .inventory
            .reserve::<Arc<Self>>(receipt.package_links.products().len())?;
        let links = &receipt.package_links;
        let operation = program.operation();
        let tables = links.world_tables(operation)?;
        if let Some(held) = program.held_package_relation(relative_prefix) {
            if held.len() != tables.len()
                || held.iter().any(|(key, relation)| {
                    !tables
                        .get(key)
                        .is_some_and(|table| Arc::ptr_eq(table, relation))
                })
            {
                return Err(CertificationError::Mismatch("World package delivery"));
            }
            let mut union = BTreeMap::new();
            for table in held.values() {
                let issued = table.issued.get().ok_or(CertificationError::Mismatch(
                    "unissued World package relation",
                ))?;
                issued.acquire(program, receipt, interfaces)?;
                if held.len() == 1 {
                    return Ok(Arc::clone(&issued.products));
                }
                operation.reserve::<([u8; 32], [usize; 8])>(issued.products.len())?;
                for product in issued.products.iter() {
                    if let Some(old) = union.insert(*product.envelope_sha256(), Arc::clone(product))
                    {
                        if !Arc::ptr_eq(&old, product) {
                            return Err(CertificationError::Mismatch(
                                "World package product custody",
                            ));
                        }
                    }
                }
            }
            return Ok(union.into_values().collect::<Vec<_>>().into());
        }
        let mut costs = Vec::new();
        let split = tables.len() > 1;
        if split {
            operation.reserve::<usize>(links.products.len())?;
        }
        let first = operation.work_usage()?.0;
        let products: IssuedProducts = links
            .products
            .iter()
            .map(|output| {
                crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
                let before = if split { operation.work_usage()?.0 } else { 0 };
                let product = Self::issue(
                    program,
                    relative_prefix,
                    output,
                    receipt,
                    interfaces,
                    validation,
                )?;
                if split {
                    costs.push(operation.work_usage()?.0 - before);
                }
                Ok(product)
            })
            .collect::<CertResult<Vec<_>>>()?
            .into();
        let total = operation.work_usage()?.0 - first;
        for relation in tables.values().filter(|table| table.issued.get().is_none()) {
            let start = operation.work_usage()?.0;
            let (products, issue_work) = if split {
                operation.reserve::<Arc<Self>>(relation.products.len())?;
                let mut selected = Vec::with_capacity(relation.products.len());
                let mut charge = 0usize;
                for output in relation.products.iter() {
                    crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
                    let index = links
                        .products
                        .binary_search_by(|row| row.relative_path.cmp(&output.relative_path))
                        .map_err(|_| {
                            CertificationError::Mismatch("World package product subset")
                        })?;
                    selected.push(Arc::clone(&products[index]));
                    charge = charge.saturating_add(costs[index]);
                }
                (IssuedProducts::from(selected), charge)
            } else {
                (Arc::clone(&products), total)
            };
            let mut pins = BTreeMap::new();
            let mut imports = 0;
            for product in products.iter() {
                crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
                imports += product.import_interfaces.len() as u64;
                for token in std::iter::once(&product.defining_interface)
                    .chain(product.import_interface_witnesses.iter())
                {
                    let owner = (token.unit.clone(), token.module.clone());
                    if let std::collections::btree_map::Entry::Vacant(entry) = pins.entry(owner) {
                        operation
                            .reserve::<(CertifiedPackageInterface, [String; 2], [usize; 10])>(1)?;
                        operation.charge((token.unit.len() + token.module.len()) * 2)?;
                        entry.insert(Arc::clone(token));
                    }
                }
            }
            let mut inventory = blake3::Hasher::new();
            let mut capture_work = 0usize;
            for (output, product) in relation.products.iter().zip(products.iter()) {
                let canonical = format!("package-products/{}.cbor", hex(&output.sha256));
                if output.relative_path != Path::new(&canonical) {
                    return Err(CertificationError::Mismatch("World package product path"));
                }
                inventory.update(&output.sha256);
                // The logical read, digest and Arc custody of each envelope.
                capture_work = capture_work
                    .saturating_add(product.bytes().len().saturating_mul(3).saturating_add(1));
            }
            let _ = relation.issued.set(IssuedPackageRelation {
                inventory: *inventory.finalize().as_bytes(),
                capture_work,
                producer: *program.producer_sha256(),
                profile: *program.profile_sha256(),
                products: Arc::clone(&products),
                interfaces: pins,
                occurrence_products: Default::default(),
                work: issue_work.saturating_add(operation.work_usage()?.0 - start),
                imports,
            });
        }
        Ok(products)
    }

    fn issue(
        program: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
        relative_prefix: &Path,
        output: &PackageProductOutput,
        receipt: &CertifiedReceipt,
        interfaces: &PackageInterfaceCustody,
        validation: &mut PackageInterfaceValidation,
    ) -> CertResult<Arc<Self>> {
        let relative = relative_prefix.join(&output.relative_path);
        let bytes = program
            .bytes(&relative)
            .map_err(|error| CertificationError::OriginalClosure(Box::new(error)))?;
        let operation = &validation.inventory;
        let body = ParsedPackageBody::from_output(
            bytes,
            output.sha256,
            program.offered_package(&relative),
            operation,
        )?;
        let code = &body.code;
        let owner = code.owner();
        if owner.compiler_sha256 != *program.producer_sha256()
            || owner.profile_sha256 != *program.profile_sha256()
            || receipt.finalization.home_units.contains(&owner.unit)
        {
            return Err(CertificationError::Mismatch(
                "package code defining provenance",
            ));
        }
        let interface = receipt
            .packages
            .get(&(owner.unit.clone(), owner.module.clone()))
            .filter(|interface| interface.sha256 == owner.interface_sha256)
            .ok_or(CertificationError::Mismatch(
                "package code defining interface",
            ))?;
        let defining_interface = interfaces
            .get(&(owner.unit.clone(), owner.module.clone()))
            .filter(|token| token.sha256() == &interface.sha256)
            .cloned()
            .ok_or(CertificationError::Mismatch(
                "package code defining custody",
            ))?;
        operation.reserve::<[u8; 32]>(code.globals().len())?;
        operation.reserve::<Arc<CertifiedPackageInterface>>(code.globals().len())?;
        let mut import_interface_witnesses = Vec::with_capacity(code.globals().len());
        let mut import_interfaces = Vec::with_capacity(code.globals().len());
        for global in code.globals() {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            if receipt
                .finalization
                .home_units
                .contains(&global.identity.unit)
            {
                return Err(CertificationError::Mismatch(
                    "package code imports a HOME owner",
                ));
            }
            let witness = receipt
                .packages
                .get(&(global.identity.unit.clone(), global.identity.module.clone()))
                .ok_or(CertificationError::Mismatch(
                    "package code import interface",
                ))?;
            let witness = package_owner_witness(
                &global.identity.unit,
                &global.identity.module,
                &global.identity,
                &witness.sha256,
                &SourceGroupMap::new(),
                &receipt.packages,
            )?;
            let captured = interfaces
                .get(&(global.identity.unit.clone(), global.identity.module.clone()))
                .filter(|token| token.sha256() == witness.sha256())
                .cloned()
                .ok_or(CertificationError::Mismatch("package code import custody"))?;
            import_interface_witnesses.push(captured);
            import_interfaces.push(*witness.sha256());
        }
        // Import seals are part of product identity. Exact dependency binding
        // choices belong to the separately issued selected graph.
        let mut identity = Sha256::new();
        identity.update(b"tidepool.package-code-product.v1\0");
        identity.update(output.sha256);
        for seal in &import_interfaces {
            identity.update(seal);
        }
        let product_sha256 = identity.finalize().into();
        operation.reserve::<Self>(1)?;
        operation.charge(owner.unit.len().saturating_add(owner.module.len()))?;
        let descriptor = crate::artifact_inventory::ArtifactDescriptor::package_code(
            &owner.unit,
            &owner.module,
            owner.compiler_sha256,
            owner.interface_sha256,
            product_sha256,
            import_interfaces.iter().copied(),
        );
        Ok(Arc::new(Self {
            body,
            product_sha256,
            descriptor,
            import_interfaces: import_interfaces.into(),
            defining_interface,
            import_interface_witnesses: import_interface_witnesses.into(),
        }))
    }
}

#[cfg(test)]
mod storage_tests {
    use super::*;
    use crate::recovery_artifacts::RecoveryArtifactError;

    #[test]
    fn empty_held_target_has_no_product_inventory_commitment() {
        let op = InventoryOperation::new(Default::default());
        let table = Arc::new(WorldPackageRelation {
            digest: [1; 32],
            length: 0,
            occurrences: Arc::from([]),
            products: Arc::from([]),
            work: 0,
            issued: Default::default(),
        });
        let tables = BTreeMap::from([(table.digest, Arc::clone(&table))]);
        let seal = || WorldPackageRelation::held_inventory(&tables, &op);
        assert!(seal().is_err(), "empty tables still require issuance");
        table
            .issued
            .set(IssuedPackageRelation {
                inventory: *blake3::hash(&[]).as_bytes(),
                capture_work: 0,
                producer: [2; 32],
                profile: [3; 32],
                products: Arc::from([]),
                interfaces: BTreeMap::new(),
                occurrence_products: Default::default(),
                work: 0,
                imports: 0,
            })
            .unwrap();
        assert_eq!(seal().unwrap(), None);
    }

    #[test]
    fn package_body_replay_requires_exact_pin_and_full_parse_charge() {
        use tidepool_repr::execution_schema::{
            encoding::encode_projected_group, testing, ParseError,
        };

        let group = testing::projected_group(testing::wire_program(), 11).unwrap();
        let envelope = Value::Array(vec![
            Value::Text("TPPACKAGEGROUP1".into()),
            Value::Array(vec![
                Value::Text("fixture".into()),
                Value::Text("Fixture".into()),
                Value::Bytes(vec![1; 32]),
                Value::Bytes(vec![2; 32]),
                Value::Bytes(vec![3; 32]),
                Value::Bytes(vec![4; 32]),
            ]),
            Value::Bytes(encode_projected_group(&group)),
        ]);
        let mut encoded = Vec::new();
        ciborium::ser::into_writer(&envelope, &mut encoded).unwrap();
        let bytes: Arc<[u8]> = encoded.into();
        let digest = sha(&bytes);
        let cold = InventoryOperation::new(Default::default());
        cold.charge(91).unwrap();
        let parsed = ParsedPackageBody::from_output(&bytes, digest, None, &cold).unwrap();
        let cost = cold.work_usage().unwrap().0 - 91;
        assert!(cost > bytes.len());
        assert_eq!(parsed.parse_work + bytes.len(), cost);
        assert!(parsed.retention_cost() > parsed.parse_work);

        for prior in [None, Some(&parsed)] {
            let exact = InventoryOperation::new(cold.limits());
            exact.charge(exact.limits().max_work - cost).unwrap();
            let replayed = ParsedPackageBody::from_output(&bytes, digest, prior, &exact).unwrap();
            assert_eq!(replayed, parsed);
            assert_eq!(exact.work_usage().unwrap().1, 0);
            let short = InventoryOperation::new(cold.limits());
            short.charge(short.limits().max_work - cost + 1).unwrap();
            assert!(matches!(
                ParsedPackageBody::from_output(&bytes, digest, prior, &short),
                Err(CertificationError::Product(ParseError::LimitExceeded(
                    "work"
                )))
            ));
        }
        let copy: Arc<[u8]> = Arc::from(bytes.as_ref());
        for (pin, seal) in [(&copy, digest), (&bytes, [0; 32])] {
            assert!(matches!(
                ParsedPackageBody::from_output(pin, seal, Some(&parsed), &cold),
                Err(CertificationError::Mismatch("package code output digest"))
            ));
        }
    }

    // Reference data cannot issue a product. These controls stop before any
    // valid package envelope and exercise the actual bounded storage reader.
    fn reference(bytes: &[u8]) -> RecoveryPackageCodeRef {
        let digest = sha(bytes);
        RecoveryPackageCodeRef {
            version: 1,
            unit: "package-unit".into(),
            module: "Package.Module".into(),
            producer_sha256: [1; 32],
            profile_sha256: [2; 32],
            defining_version_sha256: [3; 32],
            product_sha256: [4; 32],
            envelope_path: envelope_path(&digest),
            envelope_sha256: digest,
            defining_interface: RecoveryPackageInterfaceRef {
                unit: "package-unit".into(),
                module: "Package.Module".into(),
                path: interface_path(&[5; 32]),
                sha256: [5; 32],
            },
            import_interfaces: Vec::new(),
        }
    }

    #[test]
    fn package_descriptor_preserves_captured_reference_identities() {
        #[derive(serde::Deserialize)]
        struct Fixture {
            label: String,
            reference: RecoveryPackageCodeRef,
            expected_id: crate::artifact_inventory::ArtifactId,
        }
        // Fixed metadata includes captured compiler outputs and unissued ordered,
        // reversed and repeated-seal references. It cannot issue product authority.
        let fixtures: Vec<Fixture> = serde_json::from_str(include_str!(
            "../../tests/fixtures/package-code-descriptor-identities.json"
        ))
        .unwrap();
        assert_eq!(fixtures.len(), 6);
        eprintln!(
            "retained package descriptor: {} inline bytes plus owned unit/module text",
            std::mem::size_of::<crate::artifact_inventory::ArtifactDescriptor>(),
        );
        for fixture in fixtures {
            assert_eq!(
                crate::artifact_inventory::ArtifactDescriptor::from_recovery_package_code(
                    &fixture.reference,
                )
                .id,
                fixture.expected_id,
                "{}",
                fixture.label,
            );
        }
    }

    #[test]
    fn package_storage_preserves_missing_and_corrupt_refusals() {
        let root = tempfile::tempdir().unwrap();
        let reference = reference(b"expected envelope");
        let restore = || {
            CertifiedPackageCodeProduct::restore(
                root.path(),
                &reference,
                &mut PackageInterfaceValidation::default(),
            )
        };
        assert!(matches!(
            restore(),
            Err(CertificationError::CapturedModulePayload(
                RecoveryArtifactError::Unavailable(_)
            ))
        ));
        let mut acquisition =
            crate::declaration_context::RecoveredArtifactAcquisition::new(root.path());
        let payloads = [
            crate::declaration_context::RecoveryPayloadReference::PackageCode(reference.clone()),
        ];
        let descriptors = [
            crate::artifact_inventory::ArtifactDescriptor::from_recovery_package_code(&reference),
        ];
        let mut capture = || acquisition.capture_payloads_bound(&payloads, &descriptors, &[], &[]);
        assert!(
            matches!(capture(), Err(crate::declaration_context::RecoveryInventoryError::Certification(
            crate::CompileError::CompilerEvidence(error))) if matches!(error.as_ref(),
                CertificationError::CapturedModulePayload(RecoveryArtifactError::Unavailable(_))))
        );
        std::fs::create_dir_all(root.path().join("package-code")).unwrap();
        std::fs::write(
            root.path().join(&reference.envelope_path),
            b"corrupt envelope",
        )
        .unwrap();
        assert!(matches!(
            restore(),
            Err(CertificationError::CapturedModulePayload(
                RecoveryArtifactError::DigestMismatch(_)
            ))
        ));
        assert!(
            matches!(capture(), Err(crate::declaration_context::RecoveryInventoryError::Certification(
            crate::CompileError::CompilerEvidence(error))) if matches!(error.as_ref(),
                CertificationError::CapturedModulePayload(RecoveryArtifactError::DigestMismatch(_))))
        );
    }

    #[test]
    fn package_storage_requires_versioned_content_addressed_references() {
        let root = tempfile::tempdir().unwrap();
        let original = reference(b"unissued envelope");
        for changed in [
            RecoveryPackageCodeRef {
                version: 0,
                ..original.clone()
            },
            RecoveryPackageCodeRef {
                envelope_path: PathBuf::from("../outside"),
                ..original.clone()
            },
        ] {
            assert!(matches!(
                CertifiedPackageCodeProduct::restore(
                    root.path(),
                    &changed,
                    &mut PackageInterfaceValidation::default()
                ),
                Err(CertificationError::Mismatch(
                    "package code recovery reference"
                ))
            ));
        }
        let mut missing = serde_json::to_value(&original).unwrap();
        missing
            .as_object_mut()
            .unwrap()
            .remove("defining_interface");
        assert!(serde_json::from_value::<RecoveryPackageCodeRef>(missing).is_err());
    }
}

/// Tables remain target-local. The ordered directory binds this stage's
/// labels and offsets, including repeated tables and empty targets. Weak
/// pointers cannot extend a previous offer's authority or file lifetime.
#[derive(Clone, Debug)]
pub(super) struct WorldPackageReference {
    tables: Vec<TargetTable>,
    occurrences: std::sync::Weak<[PackageOccurrenceRow]>,
    products: std::sync::Weak<[PackageProductOutput]>,
}

impl PartialEq for WorldPackageReference {
    fn eq(&self, other: &Self) -> bool {
        self.tables == other.tables
    }
}

impl Eq for WorldPackageReference {}

#[derive(Clone, Debug)]
struct TargetTable {
    target: String,
    digest: [u8; 32],
    length: u64,
    relation: std::sync::Weak<WorldPackageRelation>,
}

impl PartialEq for TargetTable {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target && self.digest == other.digest && self.length == other.length
    }
}

impl Eq for TargetTable {}

impl WorldPackageReference {
    pub(super) fn encode(&self) -> Value {
        value_array(self.tables.iter().map(|table| {
            value_array([
                value_text(&table.target),
                value_array([
                    Value::Bytes(table.digest.to_vec()),
                    Value::Integer(table.length.into()),
                ]),
            ])
        }))
    }

    fn attach(tables: Vec<TargetTable>, rows: PackageRows) -> (Self, PackageRows) {
        let reference = Self {
            tables,
            occurrences: Arc::downgrade(&rows.0),
            products: Arc::downgrade(&rows.1),
        };
        (reference, rows)
    }

    // Only the decoder's exact offset-adjusted view may use (or populate)
    // a table's checked occurrence-to-product assignment.
    fn check_custody(&self, links: &PackageLinks) -> CertResult<()> {
        if !self.occurrences.ptr_eq(&Arc::downgrade(&links.occurrences))
            || !self.products.ptr_eq(&Arc::downgrade(&links.products))
        {
            return Err(CertificationError::Mismatch("World package table custody"));
        }
        Ok(())
    }

    pub(super) fn bind(
        descriptor: &Value,
        blocks: &[Arc<WorldPackageRelation>],
        operation: &InventoryOperation,
    ) -> CertResult<(Self, PackageRows)> {
        let entries = array(descriptor)?;
        if entries.len() != blocks.len() {
            return Err(CertificationError::Mismatch(
                "World package relation descriptor",
            ));
        }
        operation.reserve::<TargetTable>(entries.len())?;
        let mut tables = Vec::with_capacity(entries.len());
        let mut rows = Vec::new();
        let mut products = BTreeMap::new();
        for (entry, table) in entries.iter().zip(blocks) {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            let pair = sized(entry, 2)?;
            let target = string(&pair[0])?;
            let (local, files) = table.bind(&pair[1])?;
            operation.charge(target.len())?;
            tables.push(TargetTable {
                target: target.to_owned(),
                digest: table.digest,
                length: table.length,
                relation: Arc::downgrade(table),
            });
            if blocks.len() == 1 {
                return Ok(Self::attach(tables, (local, files)));
            }
            // Existing stage consumers address occurrences by ordinal. Only
            // multi-target receipts need an offset-adjusted view.
            let offset = u32::try_from(rows.len())
                .map_err(|_| CertificationError::Receipt("package offset"))?;
            operation.reserve::<PackageOccurrenceRow>(local.len())?;
            for original in local.iter() {
                operation.charge(original.unit.len() + original.module.len())?;
                operation.reserve::<PackageLink>(original.imports.len())?;
                let mut row = original.clone();
                let shift = |n: u32| {
                    n.checked_add(offset)
                        .ok_or(CertificationError::Receipt("package offset"))
                };
                row.id = shift(row.id)?;
                for PackageLink::Local { occurrence } in &mut row.imports {
                    *occurrence = shift(*occurrence)?;
                }
                rows.push(row);
            }
            for file in table.products.iter() {
                operation.reserve::<(PackageProductOutput, [usize; 8])>(1)?;
                operation.charge(file.relative_path.as_os_str().len())?;
                if let Some(old) = products.insert(&file.relative_path, file) {
                    if old != file {
                        return Err(CertificationError::Mismatch("World package product path"));
                    }
                }
            }
        }
        Ok(Self::attach(
            tables,
            (
                rows.into(),
                products.into_values().cloned().collect::<Vec<_>>().into(),
            ),
        ))
    }

    pub(super) fn check_partitions(
        &self,
        links: &PackageLinks,
        operation: &InventoryOperation,
    ) -> CertResult<()> {
        let mismatch = || CertificationError::Mismatch("World package target range");
        if self.tables.len() != links.target_roots.len() {
            return Err(mismatch());
        }
        operation.reserve::<[usize; 10]>(self.tables.len())?;
        let mut ranges = BTreeMap::new();
        let mut start = 0usize;
        for table in &self.tables {
            let block = table.relation.upgrade().ok_or_else(mismatch)?;
            let end = start
                .checked_add(block.occurrences.len())
                .ok_or_else(mismatch)?;
            if ranges.insert(table.target.as_str(), start..end).is_some() {
                return Err(mismatch());
            }
            start = end;
        }
        let check = |label: &str, slots: &[PackageLink]| {
            let range = ranges.get(label).ok_or_else(mismatch)?;
            if slots
                .iter()
                .all(|slot| range.contains(&(slot.occurrence() as usize)))
            {
                Ok(())
            } else {
                Err(mismatch())
            }
        };
        for (target, slots) in links.target_roots.iter() {
            check(target, slots)?;
        }
        for (key, slots) in links.home_roots.iter() {
            check(&key.target, slots)?;
        }
        for (key, slots) in links.original_use_roots.iter() {
            for (_, slot) in slots {
                check(&key.target, std::slice::from_ref(slot))?;
            }
        }
        Ok(())
    }
}

type PackageRows = (Arc<[PackageOccurrenceRow]>, Arc<[PackageProductOutput]>);
type IssuedProducts = Arc<[Arc<CertifiedPackageCodeProduct>]>;

/// Published with the exact file generation after successful final-stage
/// sealing. The offer owner also checks requirements and inventory limits.
#[derive(Debug)]
pub(crate) struct WorldPackageRelation {
    digest: [u8; 32],
    length: u64,
    occurrences: Arc<[PackageOccurrenceRow]>,
    products: Arc<[PackageProductOutput]>,
    work: usize,
    issued: std::sync::OnceLock<IssuedPackageRelation>,
}

#[derive(Debug)]
struct IssuedPackageRelation {
    inventory: [u8; 32],
    capture_work: usize,
    producer: [u8; 32],
    profile: [u8; 32],
    products: IssuedProducts,
    interfaces: BTreeMap<(String, String), Arc<CertifiedPackageInterface>>,
    occurrence_products: std::sync::OnceLock<IssuedProducts>,
    work: usize,
    imports: u64,
}

impl WorldPackageRelation {
    pub(super) fn resolve_tables(
        directory: &Value,
        mut accounted: usize,
        operation: &InventoryOperation,
        mut resolve: impl FnMut(&Value, usize) -> CertResult<Arc<Self>>,
    ) -> CertResult<Vec<Arc<Self>>> {
        let entries = array(directory)?;
        operation.reserve::<Arc<Self>>(entries.len())?;
        entries
            .iter()
            .map(|entry| {
                let table = resolve(&sized(entry, 2)?[1], accounted)?;
                accounted = accounted.saturating_add(table.length as usize);
                Ok(table)
            })
            .collect()
    }

    pub(crate) fn held_inventory(
        tables: &BTreeMap<[u8; 32], Arc<Self>>,
        operation: &InventoryOperation,
    ) -> CertResult<Option<[u8; 32]>> {
        // A target retained alongside a nonempty sibling can later be the
        // only table in the stage. A cold transfer has no product inventory
        // frame then. The stage still authenticates the table itself.
        let mut digests = BTreeSet::new();
        for table in tables.values() {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            let issued = table.issued.get().ok_or(CertificationError::Mismatch(
                "unissued World package relation",
            ))?;
            operation.charge(issued.capture_work)?;
            if tables.len() == 1 {
                return Ok((!issued.products.is_empty()).then_some(issued.inventory));
            }
            operation.reserve::<([u8; 32], [usize; 6])>(table.products.len())?;
            digests.extend(table.products.iter().map(|file| file.sha256));
        }
        if digests.is_empty() {
            return Ok(None);
        }
        let mut inventory = blake3::Hasher::new();
        for digest in digests {
            inventory.update(&digest);
        }
        Ok(Some(*inventory.finalize().as_bytes()))
    }

    pub(crate) fn pins_products(&self, products: &[Arc<CertifiedPackageCodeProduct>]) -> bool {
        self.issued
            .get()
            .is_some_and(|issued| issued.pinned_by(products))
    }

    pub(super) fn resolve(
        descriptor: &Value,
        namespace: &Path,
        common_files: &BTreeMap<PathBuf, [u8; 32]>,
        captured: &BTreeMap<PathBuf, crate::compiler_world::WorldOutputFile>,
        receipt_bytes: usize,
        operation: &InventoryOperation,
    ) -> CertResult<Arc<Self>> {
        let reference = sized(descriptor, 2)?;
        let digest = bytes32(&reference[0])?;
        let length = number(&reference[1])?;
        let path = namespace.join(format!("{}.packages.cbor", hex(&digest)));
        let file = captured.get(&path).ok_or(CertificationError::Receipt(
            "missing World package relation",
        ))?;
        if common_files.get(&path) != Some(&digest)
            || *file.sha256() != digest
            || file.bytes().len() as u64 != length
        {
            return Err(CertificationError::Mismatch("World package relation"));
        }
        let limit = COMPILER_RECEIPT_BYTES_LIMIT.min(operation.limits().max_bytes);
        let actual = receipt_bytes.saturating_add(file.bytes().len());
        if actual > limit {
            return Err(CertificationError::SizeLimit {
                format: CertificationFormat::ProductReceipt,
                actual,
                limit,
            });
        }
        crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
        if let Some(prior) = file.package_relation.get() {
            operation.charge(prior.work)?;
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::WorldPackageRelationRowReuse,
                prior.occurrences.len() as u64,
            );
            return Ok(Arc::clone(prior));
        }
        let start = operation.work_usage()?.0;
        let value = operation.decode_value(file.bytes(), limit)?;
        operation.charge_value_copies(&value, 3)?;
        let body = sized(&value, 4)?;
        if string(&body[0])? != "TPCWPKG" || number(&body[1])? != 1 {
            return Err(CertificationError::Receipt(
                "World package relation version",
            ));
        }
        let (occurrences, products) = decode_package_relation(&body[2], &body[3], operation)?;
        let parsed = Arc::new(Self {
            digest,
            length,
            occurrences,
            products,
            work: operation.work_usage()?.0 - start,
            issued: Default::default(),
        });
        let _ = file.package_relation.set(Arc::clone(&parsed));
        Ok(parsed)
    }

    pub(super) fn bind(&self, reference: &Value) -> CertResult<PackageRows> {
        let descriptor = sized(reference, 2)?;
        if bytes32(&descriptor[0])? != self.digest || number(&descriptor[1])? != self.length {
            return Err(CertificationError::Mismatch(
                "World package relation descriptor",
            ));
        }
        Ok((Arc::clone(&self.occurrences), Arc::clone(&self.products)))
    }

    pub(crate) fn retention_cost(
        &self,
        retained: &BTreeMap<[u8; 32], crate::compiler_world::WorldOutputFile>,
        products: &[Arc<CertifiedPackageCodeProduct>],
    ) -> Option<usize> {
        let issued = self.issued.get()?;
        if products.is_empty() || !issued.pinned_by(products) {
            return None;
        }
        let products = issued.products.as_ref();
        // Body bytes and all parse work are already charged by the offer.
        let mut extra = issued.work.checked_add(std::mem::size_of_val(products))?;
        for product in products {
            let file = retained.get(product.envelope_sha256())?;
            if !Arc::ptr_eq(file.bytes(), product.bytes()) || file.offered_package.is_none() {
                return None;
            }
            extra = extra
                .checked_sub(product.bytes().len())?
                .checked_sub(product.body.parse_work)?;
        }
        for token in issued.interfaces.values() {
            if !Arc::ptr_eq(retained.get(token.sha256())?.bytes(), token.bytes()) {
                return None;
            }
        }
        self.work
            .checked_add(extra)?
            .checked_add(std::mem::size_of::<(Self, [usize; 8])>())?
            .checked_add(
                self.occurrences
                    .len()
                    .checked_mul(std::mem::size_of::<Arc<CertifiedPackageCodeProduct>>())?,
            )
    }
}

impl IssuedPackageRelation {
    // All offered tables come from the same sealed stage. A target can
    // share physical envelopes with siblings but retains only its own pins.
    fn pinned_by(&self, products: &[Arc<CertifiedPackageCodeProduct>]) -> bool {
        self.same_products(products)
            || self.products.iter().all(|pin| {
                products
                    .binary_search_by(|p| p.envelope_sha256().cmp(pin.envelope_sha256()))
                    .is_ok_and(|i| Arc::ptr_eq(pin, &products[i]))
            })
    }

    fn same_products(&self, products: &[Arc<CertifiedPackageCodeProduct>]) -> bool {
        std::ptr::eq(self.products.as_ref(), products)
    }

    fn acquire(
        &self,
        program: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
        receipt: &CertifiedReceipt,
        interfaces: &PackageInterfaceCustody,
    ) -> CertResult<()> {
        if &self.producer != program.producer_sha256() || &self.profile != program.profile_sha256()
        {
            return Err(CertificationError::Mismatch(
                "package code defining provenance",
            ));
        }
        for (key, pin) in &self.interfaces {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            if receipt.finalization.home_units.contains(&key.0)
                || receipt.packages.get(key).map(|w| &w.sha256) != Some(pin.sha256())
            {
                return Err(CertificationError::Mismatch(
                    "World package relation interface",
                ));
            }
            let current = interfaces
                .get(key)
                .filter(|token| token.sha256() == pin.sha256())
                .ok_or(CertificationError::Mismatch(
                    "World package relation custody",
                ))?;
            if !Arc::ptr_eq(current.bytes(), pin.bytes()) {
                return Err(CertificationError::Mismatch("World package interface pin"));
            }
        }
        program.operation().charge(self.work)?;
        use crate::host_work::{record_host_work, HostWorkCounter};
        record_host_work(
            HostWorkCounter::WorldPackageBodyReuse,
            self.products.len() as u64,
        );
        record_host_work(
            HostWorkCounter::WorldPackageProductReuse,
            self.products.len() as u64,
        );
        record_host_work(HostWorkCounter::WorldPackageImportReuse, self.imports);
        Ok(())
    }
}

impl PackageLinks {
    fn world_tables(
        &self,
        operation: &InventoryOperation,
    ) -> CertResult<BTreeMap<[u8; 32], Arc<WorldPackageRelation>>> {
        let mut tables = BTreeMap::new();
        if let Some(reference) = &self.world {
            reference.check_custody(self)?;
            operation.reserve::<([u8; 32], [usize; 8])>(reference.tables.len())?;
            for table in &reference.tables {
                let block = table
                    .relation
                    .upgrade()
                    .ok_or(CertificationError::Mismatch("expired World package table"))?;
                tables.insert(table.digest, block);
            }
        }
        Ok(tables)
    }

    /// Reconcile all rows once for the exact issuer and ordered product pins.
    /// The acquiring target still closes and issues its own permission subset.
    pub(crate) fn occurrence_products(
        &self,
        products: &[Arc<CertifiedPackageCodeProduct>],
        output: &crate::artifacts::invocation_output::CapturedNativeOutput<'_>,
    ) -> CertResult<IssuedProducts> {
        let mut tables = Vec::new();
        if let Some(reference) = &self.world {
            reference.check_custody(self)?;
            output
                .operation()
                .reserve::<Arc<WorldPackageRelation>>(reference.tables.len())?;
            for table in &reference.tables {
                let Some(block) = table.relation.upgrade() else {
                    tables.clear();
                    break;
                };
                if !block.issued.get().is_some_and(|issued| {
                    &issued.producer == output.producer_sha256()
                        && &issued.profile == output.profile_sha256()
                        && issued.pinned_by(products)
                }) {
                    tables.clear();
                    break;
                }
                tables.push(block);
            }
        }
        if !tables.is_empty()
            && tables.iter().all(|block| {
                block
                    .issued
                    .get()
                    .and_then(|i| i.occurrence_products.get())
                    .is_some()
            })
        {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            crate::host_work::record_host_work(
                crate::host_work::HostWorkCounter::WorldPackageOccurrenceReuse,
                self.occurrences.len() as u64,
            );
            let mut joined = Vec::new();
            for block in &tables {
                let rows = block
                    .issued
                    .get()
                    .and_then(|i| i.occurrence_products.get())
                    .ok_or(CertificationError::Mismatch(
                        "World package occurrence custody",
                    ))?;
                if tables.len() == 1 {
                    return Ok(Arc::clone(rows));
                }
                output
                    .operation()
                    .reserve::<Arc<CertifiedPackageCodeProduct>>(rows.len())?;
                joined.extend_from_slice(rows);
            }
            return Ok(joined.into());
        }
        let mut by_envelope = BTreeMap::new();
        for product in products {
            if by_envelope
                .insert(*product.envelope_sha256(), product)
                .is_some()
            {
                return Err(CertificationError::Mismatch(
                    "captured output contains duplicate package envelope products",
                ));
            }
        }
        let mut occurrence_products = Vec::with_capacity(self.occurrences.len());
        for row in self.occurrences() {
            crate::host_work::checkpoint().map_err(CertificationError::Interrupted)?;
            let product = by_envelope
                .get(row.envelope_sha256())
                .copied()
                .ok_or_else(|| {
                    CertificationError::Mismatch(
                        "selected occurrence lacks its authenticated product",
                    )
                })?;
            product.check_link_provenance(output)?;
            let owner = product.code().owner();
            if owner.unit != row.unit()
                || owner.module != row.module()
                || owner.interface_sha256 != *row.defining_interface_sha256()
                || owner.defining_version_sha256 != *row.defining_version_sha256()
                || product.code().globals().len() != row.imports().len()
            {
                return Err(CertificationError::Mismatch(
                    "package occurrence differs from its captured product contract",
                ));
            }
            occurrence_products.push(Arc::clone(product));
        }
        let rows: IssuedProducts = occurrence_products.into();
        let mut start = 0;
        for block in &tables {
            let end = start + block.occurrences.len();
            let issued = block.issued.get().ok_or(CertificationError::Mismatch(
                "World package occurrence custody",
            ))?;
            let local = if tables.len() == 1 {
                Arc::clone(&rows)
            } else {
                output
                    .operation()
                    .reserve::<Arc<CertifiedPackageCodeProduct>>(end - start)?;
                Arc::from(&rows[start..end])
            };
            let _ = issued.occurrence_products.set(local);
            start = end;
        }
        Ok(rows)
    }
}
