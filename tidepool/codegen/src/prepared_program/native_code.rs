//! Preparation preserves the selected immutable dependency graph separately
//! from the body image cache. Equal images need not have equal dependencies.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use tidepool_repr::execution_schema::ValueId;
use tidepool_repr::native_code::{NativeCodeBody, NativeCodeId, NativeCodeImport, NativeCodeRef};

use super::{
    package_literals::LiteralBindings, CompileError, CompiledProgram, DemandedPackageImage,
    ExecutionError, HostEntries, ImageRegistry, NativeExportRequest, PackageLiteral,
    SourceInstanceDomain,
};

/// An exact linked code reference and the image prepared from its own body.
/// This carries no source admission or permission to install a live instance.
pub struct PreparedNativeCode {
    code: NativeCodeRef,
    image: PreparedNativeImage,
    // Only already complete children can enter this immutable projection.
    // A recursive component therefore cannot form a strong reference cycle.
    children: OnceLock<Box<[Arc<PreparedNativeCode>]>>,
}

enum PreparedNativeImage {
    Home(Arc<CompiledProgram>),
    Package(Arc<DemandedPackageImage>),
}

impl PreparedNativeCode {
    pub fn prepare(
        code: NativeCodeRef,
        images: &BTreeMap<NativeCodeId, Arc<Self>>,
        registry: &ImageRegistry,
    ) -> Result<Self, CompileError> {
        let literals =
            LiteralBindings::select_linked(&code.body().definitions(), code.imports(), images)?;
        let image = match code.body() {
            NativeCodeBody::Home(body) => {
                PreparedNativeImage::Home(CompiledProgram::prepare_home_literals(
                    body,
                    &literals,
                    registry,
                    HostEntries::DefinitionsOnly,
                )?)
            }
            NativeCodeBody::Package(body) => PreparedNativeImage::Package(Arc::new(
                DemandedPackageImage::prepare_selected(body.clone(), &literals, registry)?,
            )),
        };
        Ok(Self {
            code,
            image,
            children: OnceLock::new(),
        })
    }

    /// A complete compiled subtree can be borrowed without another registry
    /// walk. Runtime slot selection and source authority are independent.
    pub fn prepared_children(&self) -> Option<&[Arc<Self>]> {
        self.children.get().map(AsRef::as_ref)
    }

    /// Remember exactly the linked children whose own preparation is complete.
    /// An absent child or a recursive edge leaves the whole parent unpublished.
    pub fn retain_complete_children(&self, programs: &BTreeMap<NativeCodeId, Arc<Self>>) {
        if self.children.get().is_some() {
            return;
        }
        let mut children = BTreeMap::new();
        for import in self.code.imports() {
            if let NativeCodeImport::Code { code, .. } = import {
                let Some(child) = programs.get(&code.id()) else {
                    return;
                };
                if child.code != code || child.children.get().is_none() {
                    return;
                }
                children.entry(code.id()).or_insert_with(|| child.clone());
            }
        }
        self.children
            .get_or_init(|| children.into_values().collect());
    }

    pub fn code(&self) -> &NativeCodeRef {
        &self.code
    }

    pub fn image(&self) -> &Arc<CompiledProgram> {
        match &self.image {
            PreparedNativeImage::Home(image) => image,
            PreparedNativeImage::Package(image) => image.image(),
        }
    }

    /// Project an immutable literal using this code's exact package owner.
    /// This does not install an instance or confer HOME source authority.
    pub fn package_literal(&self, value: ValueId) -> Option<PackageLiteral> {
        self.package_image()?.package_literal(value)
    }

    pub fn request(
        self: &Arc<Self>,
        domain: SourceInstanceDomain,
        value: ValueId,
    ) -> Result<NativeExportRequest, ExecutionError> {
        NativeExportRequest::from_code(Arc::clone(self), domain, value)
    }

    pub(super) fn package_image(&self) -> Option<&Arc<DemandedPackageImage>> {
        match &self.image {
            PreparedNativeImage::Home(_) => None,
            PreparedNativeImage::Package(image) => Some(image),
        }
    }
}
