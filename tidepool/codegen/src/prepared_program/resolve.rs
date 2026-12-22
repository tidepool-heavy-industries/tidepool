//! Machine-wide application targets. Descriptor ownership identifies the
//! program; full logical signatures establish application compatibility.
//! Generated callers borrow pinned signature metadata owned by their code.

use super::instance::InstanceImage;
use super::plan::DescriptorSlot;
use super::roots::InstallationEnvironment;
use super::CompiledProgram;
use crate::machine_state::MachineState;
use cranelift_module::FuncId;
use tidepool_repr::execution_schema::Signature;

pub(super) struct CallableExport {
    pub descriptor_slot: DescriptorSlot,
    pub function: FuncId,
    pub signature: Signature,
}

impl CompiledProgram {
    pub(super) fn enter_targets<'a>(
        &'a self,
        descriptors: &'a [usize],
    ) -> impl Iterator<Item = (usize, *const u8)> + 'a {
        self.thunk_entries.iter().map(move |&(slot, function)| {
            (
                descriptors[slot.index()],
                self.pipeline.get_function_ptr(function),
            )
        })
    }
}

impl InstanceImage {
    /// Dispatch uses exactly the headers native code loads from this
    /// environment. Repeated installations of the same code have distinct
    /// function, PAP and thunk identities.
    pub(super) fn register_dispatch(
        &self,
        program: &CompiledProgram,
        machine: &MachineState,
        environment: &InstallationEnvironment,
    ) {
        debug_assert_eq!(environment.descriptors, self.descriptor_words.as_ptr());
        machine.register_prepared_entries(
            (environment as *const InstallationEnvironment).cast(),
            program.callables.iter().map(|offer| {
                (
                    self.descriptor_words[offer.descriptor_slot.index()],
                    offer.signature.clone(),
                    program.pipeline.get_function_ptr(offer.function),
                )
            }),
            program.enter_targets(&self.descriptor_words),
        );
    }
}
