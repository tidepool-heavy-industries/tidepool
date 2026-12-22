//! Identity and immutable descriptor/static ownership of one code installation.

use super::{CompiledProgram, DescriptorMetadata, ExecutionError};
use std::collections::BTreeMap;
use std::sync::Arc;
use tidepool_heap::execution_descriptor::ObjectDescriptor;
use tidepool_heap::static_region::StaticRegion;

/// The same code may have several instances with distinct closure identities.
/// Machines hold their own root blocks and native environments for this owner.
pub(crate) struct InstanceImage {
    pub(crate) descriptors: Vec<Arc<ObjectDescriptor>>,
    pub(crate) descriptor_registry: BTreeMap<usize, DescriptorMetadata>,
    pub(crate) statics: Arc<StaticRegion>,
    pub(crate) descriptor_words: Box<[usize]>,
    headers: BTreeMap<usize, usize>,
    instance_descriptor_slots: std::ops::RangeFrom<usize>,
}

/// Native slot numbers are assigned in this vector's order by ProgramPlan.
pub(super) fn descriptor_words(descriptors: &[Arc<ObjectDescriptor>]) -> Box<[usize]> {
    descriptors
        .iter()
        .map(|d| d.initial_header_word())
        .collect()
}

impl InstanceImage {
    pub(crate) fn new(code: &CompiledProgram) -> Result<Arc<Self>, ExecutionError> {
        let mut replacements = BTreeMap::new();
        let mut headers = BTreeMap::new();
        let mut descriptor_registry = BTreeMap::new();
        let mut descriptors = Vec::with_capacity(code.descriptors.len());
        for (slot, template) in code.descriptors.iter().enumerate() {
            let header = template.initial_header_word();
            let meaning = &code.descriptor_registry[&header].meaning;
            let descriptor = if code.instance_descriptor_slots.contains(&slot) {
                let replacement = Arc::new((**template).clone());
                replacements.insert(header, Arc::clone(&replacement));
                replacement
            } else {
                Arc::clone(template)
            };
            let installed = descriptor.initial_header_word();
            headers.insert(header, installed);
            descriptor_registry.insert(
                installed,
                DescriptorMetadata {
                    descriptor: Arc::clone(&descriptor),
                    meaning: meaning.clone(),
                },
            );
            descriptors.push(descriptor);
        }
        let statics = Arc::new(code.statics.instantiate_with_descriptors(&replacements)?);
        Ok(Arc::new(Self {
            descriptor_words: descriptor_words(&descriptors),
            instance_descriptor_slots: code.instance_descriptor_slots.clone(),
            descriptors,
            descriptor_registry,
            statics,
            headers,
        }))
    }

    /// These are exactly the dispatch and descriptor rows to retire when
    /// the installation leaves a machine. The shared prefix has no owner.
    pub(super) fn owned_headers(&self) -> &[usize] {
        &self.descriptor_words[self.instance_descriptor_slots.clone()]
    }

    pub(crate) fn header(&self, template: usize) -> usize {
        self.headers[&template]
    }
}
