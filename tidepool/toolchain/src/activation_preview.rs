//! Immutable pure renderers specialized against original compiler type and
//! instance evidence. Concrete mounted-value authority belongs to the runtime.
use std::path::Path;
use std::sync::Arc;

use ciborium::value::Value;
use tidepool_repr::execution_schema::PreparedProgram;
use tidepool_repr::DataConTable;

use crate::checked_cell::{
    array, decode, encode_signature, hash, hex, read, read_table, row, string, text,
    CanonicalInputTypeWitness, ExactHostBindingInterface, ExactHostBindingPrototype,
};
use crate::declaration_context::{
    CompletedOriginalExecution, ExactDeclarationContext, OriginalExecutionEvidence,
};
use crate::CompileError;

#[derive(Clone, Debug)]
pub struct ActivationPreviewSpecification {
    pub original_context_digest: [u8; 32],
    pub budget: u64,
    pub template_source: String,
}

/// Compiler-issued display facts, independent of a particular mounted value.
/// Its retained projection includes complete instance and negative evidence,
/// canonical input type, package identity, and original native capture custody.
#[derive(Clone, Debug)]
pub struct OriginalDisplayContext {
    identity: [u8; 32],
    declarations: Arc<ExactDeclarationContext>,
    execution: Arc<OriginalExecutionEvidence>,
    witness: CanonicalInputTypeWitness,
    input_interfaces: Arc<crate::declaration_context::SelectedTypeInterfaces>,
}

impl OriginalDisplayContext {
    pub fn issue(
        prototype: &ExactHostBindingPrototype,
        original: CompletedOriginalExecution<'_>,
    ) -> Result<Arc<Self>, CompileError> {
        validate_original_display_context(prototype, &original)?;
        let declarations =
            Arc::new(original.original_display_projection(prototype.type_interfaces())?);
        let witness = prototype
            .original_input_type()
            .expect("validated live input")
            .clone();
        let mut identity = blake3::Hasher::new();
        identity.update(b"TPEXACTDISPLAYEXECUTION1\0");
        identity.update(&original.evidence().identity());
        identity.update(&declarations.display_identity(witness.original_bytes()));
        Ok(Arc::new(Self {
            identity: *identity.finalize().as_bytes(),
            declarations,
            execution: original.evidence().clone(),
            witness,
            input_interfaces: prototype.type_interfaces().clone(),
        }))
    }

    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }
    pub fn declarations(&self) -> &Arc<ExactDeclarationContext> {
        &self.declarations
    }
    pub fn execution_evidence(&self) -> &Arc<OriginalExecutionEvidence> {
        &self.execution
    }
    pub(crate) fn original_preview_interface_graph(
        &self,
    ) -> Result<
        std::collections::BTreeMap<
            crate::declaration_join::ExactModuleIdentity,
            crate::declaration_context::TemplateInterfaceNode,
        >,
        CompileError,
    > {
        self.execution.preview_graph(&self.declarations)
    }
    pub fn matches_prototype(&self, prototype: &ExactHostBindingPrototype) -> bool {
        prototype.producer() == self.declarations.toolchain_identity_sha256()
            && self
                .input_interfaces
                .same_authenticated_interfaces(prototype.type_interfaces())
            && prototype.original_input_type().is_some_and(|witness| {
                witness == &self.witness
                    && witness.original_bytes() == self.witness.original_bytes()
            })
    }
}

impl OriginalDisplayContext {
    /// Compare the closed observations used to specialize physical display code.
    /// Each execution consumer still retains its own captured acquisitions.
    pub fn same_recorded_facts(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.execution.same_recorded_facts(&other.execution)
                && self.declarations.same_recorded_facts(&other.declarations)
                && self.same_display_inputs(other))
    }

    /// Compare an issued display together with its actual execution selection.
    pub fn same_authenticated_display(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self
                .execution
                .same_authenticated_execution(&other.execution)
                && self
                    .declarations
                    .same_authenticated_context(&other.declarations)
                && self.same_display_inputs(other))
    }

    fn same_display_inputs(&self, other: &Self) -> bool {
        self.declarations
            .same_display_observations(&other.declarations)
            && self.witness == other.witness
            && self.witness.original_bytes() == other.witness.original_bytes()
            && self
                .input_interfaces
                .same_authenticated_interfaces(&other.input_interfaces)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivationPreviewDisposition {
    Rendered,
    Opaque,
}

pub(crate) struct ActivationPreviewOffer {
    pub(crate) specification: ActivationPreviewSpecification,
    pub(crate) prototype: Arc<ExactHostBindingPrototype>,
    pub(crate) display_context: Arc<OriginalDisplayContext>,
}

impl ActivationPreviewOffer {
    pub(crate) fn validate(&self) -> Result<(), CompileError> {
        let spec = &self.specification;
        if spec.original_context_digest == [0; 32]
            || spec.template_source.len() > 32 << 20
            || spec
                .template_source
                .matches("{{ACTIVATION_PREVIEW}}")
                .count()
                != 1
            || spec
                .template_source
                .matches("TidepoolActivationInput")
                .count()
                != 1
            || spec.template_source.contains("{{TURN_STMT}}")
            || spec.template_source.contains("{{BINDERS}}")
            || self.prototype.original_input_type().is_none()
            || spec.original_context_digest != self.display_context.identity()
            || !self.display_context.matches_prototype(&self.prototype)
        {
            return Err(failure(
                "pure activation preview has another input or recipe",
            ));
        }
        Ok(())
    }

    pub(crate) fn authorization(&self, original_interfaces: Value) -> Result<Value, CompileError> {
        self.validate()?;
        let witness = self
            .prototype
            .original_input_type()
            .expect("validated input");
        Ok(array([
            text(crate::artifacts::CheckedPurpose::ActivationPreview.wire_tag()),
            text(hex(&self.specification.original_context_digest)),
            Value::Integer(self.specification.budget.into()),
            text(hash(self.specification.template_source.as_bytes())),
            encode_signature(witness.signature()),
            Value::Bytes(witness.original_bytes().to_vec()),
            original_interfaces,
            self.display_context.execution_evidence().preview_root(),
        ]))
    }

    pub(crate) fn unavailable(&self, root: &Path, request: &str) -> Result<bool, CompileError> {
        let path = root.join("activation-preview-unavailable.cbor");
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
            Ok(_) => {}
        }
        self.validate()?;
        let receipt = decode(&read(&path, 4 << 20)?)?;
        let fields = row(&receipt, 6)?;
        let witness = self
            .prototype
            .original_input_type()
            .expect("validated input");
        if string(&fields[0])? != "TPEXACTACTIVATIONRENDERERUNAVAILABLE1"
            || string(&fields[1])? != "1"
            || string(&fields[2])? != request
            || string(&fields[3])? != hex(&self.specification.original_context_digest)
            || string(&fields[4])? != hash(self.specification.template_source.as_bytes())
            || fields[5] != Value::Bytes(witness.original_bytes().to_vec())
            || root.join("turn.cbor").exists()
        {
            return Err(failure(
                "unavailable activation preview differs from its original offer",
            ));
        }
        Ok(true)
    }

    pub(crate) fn seal(
        &self,
        root: &Path,
        request: crate::declaration_context::ExactReceiptAdmission<'_>,
        source: &str,
        target: &Arc<PreparedProgram>,
    ) -> Result<SealedPreviewNativeAuthority, CompileError> {
        self.validate()?;
        let receipt = decode(&read(root.join("activation-preview.cbor"), 4 << 20)?)?;
        let fields = row(&receipt, 7)?;
        if string(&fields[0])? != "TPEXACTACTIVATIONRENDERER1"
            || string(&fields[1])? != "1"
            || string(&fields[2])? != request.physical_request().request_sha256
            || string(&fields[3])? != hex(&self.specification.original_context_digest)
            || string(&fields[4])? != hash(source.as_bytes())
        {
            return Err(failure(
                "activation preview receipt differs from its protected offer",
            ));
        }
        let Value::Bytes(bytes) = &fields[5] else {
            return Err(failure(
                "activation preview canonical input witness is absent",
            ));
        };
        let witness = CanonicalInputTypeWitness::from_bytes(bytes)?;
        let original = self
            .prototype
            .original_input_type()
            .expect("validated live input");
        if &witness != original
            || witness.original_bytes() != original.original_bytes()
            || witness.signature().names() != original.signature().names()
        {
            return Err(failure(
                "activation preview changed the original input type",
            ));
        }
        let disposition = decode_disposition(&fields[6])?;
        let turn = decode(&read(root.join("turn.cbor"), 32 << 20)?)?;
        let turn = row(&turn, 2)?;
        let expression = row(&turn[1], 3)?;
        if string(&turn[0])? != "Expr" || string(&expression[2])? != source {
            return Err(failure(
                "activation preview exported a binding or changed its recipe",
            ));
        }
        let sites = crate::turn_observations::decode_turn_yield_sites(&expression[1])?;
        if !sites.is_empty() {
            return Err(failure("pure activation preview emitted suspension sites"));
        }
        Ok(SealedPreviewNativeAuthority {
            request: SealedPreviewRequest(Arc::from(
                request.physical_request().request_sha256.as_str(),
            )),
            basis: request.compiler_inputs().shared_compiler_source_support(),
            preview: Arc::new(ExactCompiledActivationPreview {
                prototype: self.prototype.clone(),
                specification: self.specification.clone(),
                target: target.clone(),
                table: read_table(root, target)?,
                yield_sites_digest: crate::artifacts::yield_sites_metadata_digest(&sites)?,
                disposition,
                display_context: self.display_context.clone(),
            }),
        })
    }
}

/// The original compiler proof retains the complete admitted interface
/// environment. Native execution is demanded later by the selected preview;
/// a nominal input type does not require its owner's native code by itself.
pub(crate) fn validate_original_display_context(
    prototype: &ExactHostBindingPrototype,
    original: &CompletedOriginalExecution<'_>,
) -> Result<(), CompileError> {
    let context = original.context();
    if prototype.producer() != context.toolchain_identity_sha256() {
        return Err(failure(
            "activation preview has another original compiler producer",
        ));
    }
    let _ = context
        .as_ref()
        .clone()
        .extend_type_interfaces(prototype.type_interfaces())?;
    if prototype.original_input_type().is_none() {
        return Err(failure(
            "activation preview requires original live input authority",
        ));
    }
    Ok(())
}

/// Reuse authored implementations from the original context without issuing
/// additional native availability.
pub(crate) fn original_native_declaration_inputs(
    display: &OriginalDisplayContext,
    producer: &[u8],
) -> Result<Option<crate::declaration_context::OriginalCompilerInputs>, CompileError> {
    let context = display.declarations();
    if context.toolchain_identity_sha256()
        != crate::artifact_inventory::CanonicalProducerIdentity::from_producer_bytes(producer)
            .sha256()
    {
        return Err(CompileError::ExtractFailed(
            "activation original producer changed".into(),
        ));
    }
    crate::declaration_context::OriginalCompilerInputs::reuse_selected_authored(context)
}

#[derive(Debug)]
pub struct ExactCompiledActivationPreview {
    prototype: Arc<ExactHostBindingPrototype>,
    specification: ActivationPreviewSpecification,
    target: Arc<PreparedProgram>,
    table: DataConTable,
    yield_sites_digest: [u8; 32],
    disposition: ActivationPreviewDisposition,
    display_context: Arc<OriginalDisplayContext>,
}

impl ExactCompiledActivationPreview {
    pub fn matches_input(&self, input: &ExactHostBindingInterface) -> bool {
        match (
            self.prototype.original_input_type(),
            input.original_input_type(),
        ) {
            (Some(original), Some(mounted)) => {
                original == mounted
                    && original.metadata_digest() == mounted.metadata_digest()
                    && self.prototype.producer() == input.prototype().producer()
            }
            _ => false,
        }
    }
    pub fn original_context_digest(&self) -> [u8; 32] {
        self.specification.original_context_digest
    }
    pub fn original_display_context(&self) -> &Arc<OriginalDisplayContext> {
        &self.display_context
    }
    pub fn template_source(&self) -> &str {
        &self.specification.template_source
    }
    pub fn budget(&self) -> u64 {
        self.specification.budget
    }
    pub fn disposition(&self) -> ActivationPreviewDisposition {
        self.disposition
    }
    pub fn target_owned(&self) -> Arc<PreparedProgram> {
        self.target.clone()
    }
    pub fn matches_target(&self, target: &PreparedProgram) -> bool {
        std::ptr::eq(self.target.as_ref(), target) || self.target.as_ref() == target
    }
    pub fn validate_table(&self, table: &DataConTable) -> Result<(), CompileError> {
        if table != &self.table {
            return Err(failure("activation preview constructor metadata changed"));
        }
        Ok(())
    }
    pub fn validate_yield_sites(&self, sites: &[crate::YieldSite]) -> Result<(), CompileError> {
        if crate::artifacts::yield_sites_metadata_digest(sites)? != self.yield_sites_digest {
            return Err(failure("activation preview typed-site metadata changed"));
        }
        Ok(())
    }
    /// A pure renderer has no input-type source. Its original display execution
    /// is distinct from the renderer's admitted compilation context.
    pub fn original_source(
        &self,
        target: &PreparedProgram,
        table: &DataConTable,
        sites: &[crate::YieldSite],
    ) -> Result<crate::declaration_context::ValidatedOriginalSource<'_>, CompileError> {
        if !self.matches_target(target) {
            return Err(failure(
                "activation preview belongs to another prepared target",
            ));
        }
        self.validate_table(table)?;
        self.validate_yield_sites(sites)?;
        Ok(
            crate::declaration_context::ValidatedOriginalSource::pure_preview(
                &self.display_context,
            ),
        )
    }
    pub fn original_execution_context(
        &self,
        target: &PreparedProgram,
        table: &DataConTable,
        sites: &[crate::YieldSite],
    ) -> Result<Arc<ExactDeclarationContext>, CompileError> {
        Ok(self
            .original_source(target, table, sites)?
            .execution()
            .context()
            .clone())
    }
}

fn decode_disposition(value: &Value) -> Result<ActivationPreviewDisposition, CompileError> {
    match string(value)? {
        "rendered" => Ok(ActivationPreviewDisposition::Rendered),
        "opaque" => Ok(ActivationPreviewDisposition::Opaque),
        _ => Err(failure("activation preview disposition is unknown")),
    }
}
fn failure(message: &str) -> CompileError {
    CompileError::ExtractFailed(message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_disposition_does_not_accept_missing_evidence_or_infrastructure_as_opaque() {
        assert_eq!(
            decode_disposition(&text("rendered")).unwrap(),
            ActivationPreviewDisposition::Rendered
        );
        assert_eq!(
            decode_disposition(&text("opaque")).unwrap(),
            ActivationPreviewDisposition::Opaque
        );
        for refused in [
            "original-display-evidence-unavailable",
            "worker-failure",
            "budget",
            "",
            "Opaque",
        ] {
            assert!(decode_disposition(&text(refused)).is_err());
        }
    }
}

#[cfg(test)]
#[path = "activation_preview/native_declaration_input_tests.rs"]
pub(crate) mod native_declaration_input_tests;

/// Direct private Source uses authorized by one sealed pure preview. Dependencies
/// retained by each contribution remain custody, not additional executable roots.
pub(crate) struct PreviewSourceChoices {
    target: Arc<PreparedProgram>,
    basis: Arc<crate::artifact_inventory::CompilerSourceSupport>,
    operation: Arc<tidepool_repr::execution_schema::InventoryOperation>,
    roots: std::collections::BTreeMap<
        crate::certified_products::ReceiptImportOwner,
        crate::declaration_context::ChosenNativeGroupSupport,
    >,
}

impl std::fmt::Debug for PreviewSourceChoices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreviewSourceChoices")
            .field("direct_uses", &self.roots.len())
            .finish_non_exhaustive()
    }
}

/// Only an issued activation receipt can authorize a selected inventory.
/// Recheck the physical request when its products meet the source evidence.
#[derive(Clone)]
pub(crate) struct SealedPreviewRequest(Arc<str>);

impl SealedPreviewRequest {
    pub(crate) fn matches(
        &self,
        admission: &crate::declaration_context::ExactProductAdmission<'_>,
    ) -> bool {
        admission
            .exact_request_identity()
            .is_ok_and(|request| request.request_sha256() == self.0.as_ref())
    }
}

pub(crate) struct SealedPreviewNativeAuthority {
    request: SealedPreviewRequest,
    preview: Arc<ExactCompiledActivationPreview>,
    basis: Arc<crate::artifact_inventory::CompilerSourceSupport>,
}

impl SealedPreviewNativeAuthority {
    pub(crate) fn request(&self) -> &SealedPreviewRequest {
        &self.request
    }

    pub(crate) fn into_preview(self) -> Arc<ExactCompiledActivationPreview> {
        self.preview
    }

    pub(crate) fn source_choices(
        &self,
        imports: &crate::certified_products::AuthenticatedTargetImports,
        selection: &crate::certified_products::CertifiedSourceSelection,
        operation: &Arc<tidepool_repr::execution_schema::InventoryOperation>,
    ) -> Result<Arc<PreviewSourceChoices>, CompileError> {
        if !Arc::ptr_eq(&self.preview.target, imports.target()) {
            return Err(failure("preview native choices belong to another target"));
        }
        let basis = selection
            .request_source_support()
            .ok_or_else(|| failure("preview native choices lack request support"))?;
        if !Arc::ptr_eq(basis, &self.basis) {
            return Err(failure(
                "preview native choices differ from the sealed request owner",
            ));
        }
        let graph = self
            .preview
            .display_context
            .original_preview_interface_graph()?;
        let mut roots = std::collections::BTreeMap::new();
        for reference in imports.owners() {
            crate::host_work::checkpoint()?;
            if let Some(chosen) = selection.choose_preview_source(reference, &graph, operation)? {
                operation
                    .reserve::<(
                        crate::certified_products::ReceiptImportOwner,
                        crate::declaration_context::ChosenNativeGroupSupport,
                    )>(1)
                    .map_err(|error| CompileError::CompilerEvidence(Box::new(error.into())))?;
                roots.insert(reference.clone(), chosen);
            }
        }
        Ok(Arc::new(PreviewSourceChoices {
            target: self.preview.target.clone(),
            basis: basis.clone(),
            operation: operation.clone(),
            roots,
        }))
    }
}

impl PreviewSourceChoices {
    pub(crate) fn require_owner(
        &self,
        imports: &crate::certified_products::AuthenticatedTargetImports,
        selection: &crate::certified_products::CertifiedSourceSelection,
        operation: &Arc<tidepool_repr::execution_schema::InventoryOperation>,
    ) -> Result<(), CompileError> {
        if !Arc::ptr_eq(&self.target, imports.target())
            || !Arc::ptr_eq(&self.operation, operation)
            || !selection
                .request_source_support()
                .is_some_and(|basis| Arc::ptr_eq(basis, &self.basis))
        {
            return Err(failure(
                "preview native choices belong to another target or input operation",
            ));
        }
        Ok(())
    }

    pub(crate) fn get(
        &self,
        reference: &crate::certified_products::ReceiptImportOwner,
    ) -> Option<&crate::declaration_context::ChosenNativeGroupSupport> {
        self.roots.get(reference)
    }
}
