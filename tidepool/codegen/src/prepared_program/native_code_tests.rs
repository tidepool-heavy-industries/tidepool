//! Test composition of the public linked-code and preparation owners.

use super::{ImageRegistry, PreparedNativeCode};
use std::collections::BTreeMap;
use std::sync::Arc;
use tidepool_repr::execution_schema::InventoryOperation;
use tidepool_repr::native_code::{
    NativeCodeBody, NativeCodeComponent, NativeCodeId, NativeCodePlan, NativeCodePlanImport,
};

pub(crate) fn prepare(
    body: NativeCodeBody,
    imports: Vec<NativeCodePlanImport>,
    images: &BTreeMap<NativeCodeId, Arc<PreparedNativeCode>>,
    registry: &ImageRegistry,
) -> Arc<PreparedNativeCode> {
    let code = NativeCodeComponent::link(
        &[NativeCodePlan { body, imports }],
        &[0],
        &InventoryOperation::new(Default::default()),
    )
    .unwrap()
    .remove(0);
    Arc::new(PreparedNativeCode::prepare(code, images, registry).unwrap())
}

pub(crate) fn prepare_closed(
    body: NativeCodeBody,
    registry: &ImageRegistry,
) -> Arc<PreparedNativeCode> {
    prepare(body, vec![], &BTreeMap::new(), registry)
}
