//! Compose the admitted cell's ModelCall service from the embedded run owners.
use std::{marker::PhantomData, sync::Arc};

use super::run_auth::RunAuth;
use exomonad_actor::{
    ActorDescriptor, AdmittedModelIdentity, CellModelBinding, CellModelFactory, ModelPermissions,
    ModelReq,
};
use harness::{
    engine::ResponsesTransport, invocation::Limits, store::Store, transport::Auth,
    turn::JobScheduler,
};
use tidepool_effect::{DeferredEffect, Response};
use tidepool_handlers::handlers::model::ModelService;
use tidepool_repr::{DataConTable, PrincipalId};
use tidepool_runtime::session::WorkbenchExecutionId;

use super::{embedded_harness::EmbeddedHarnessRuntime, embedded_service::EmbeddedService};
use crate::{
    exomonad::model_catalog::{ResolvedCatalog, ResolvedModel},
    model_turn::{CellModelService, ModelPolicy},
};

type ProviderTransport<C> = dyn Fn(&str) -> Result<C, String> + Send + Sync;

struct EmbeddedCellModelFactory<A, C> {
    runtime: tokio::runtime::Handle,
    store: Arc<Store>,
    scheduler: Arc<JobScheduler>,
    catalog: Option<Arc<ResolvedCatalog>>,
    transport: Arc<ProviderTransport<C>>,
    auth: PhantomData<fn() -> A>,
}

impl<A: Auth + 'static, C: ResponsesTransport + 'static> EmbeddedCellModelFactory<A, C> {
    fn new(
        store: Arc<Store>,
        scheduler: Arc<JobScheduler>,
        catalog: Option<Arc<ResolvedCatalog>>,
        transport: impl Fn(&str) -> Result<C, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            runtime: tokio::runtime::Handle::current(),
            store,
            scheduler,
            catalog,
            transport: Arc::new(transport),
            auth: PhantomData,
        }
    }

    fn selected_transport(
        &self,
        descriptor: &ActorDescriptor,
    ) -> Result<Arc<crate::model_turn::SelectedTransport<C>>, String> {
        let catalog = self
            .catalog
            .clone()
            .ok_or("no frozen model catalog is admitted")?;
        let permissions = descriptor.capabilities().model_permissions().clone();
        let transport = self.transport.clone();
        Ok(Arc::new(move |choice| {
            let selected = admitted_catalog_model(&catalog, &permissions, choice)?;
            Ok((
                transport(&selected.provider)?,
                selected.model.value().to_owned(),
                super::reasoning_effort(&choice.reasoning),
            ))
        }))
    }
}

impl<A: Auth + 'static, C: ResponsesTransport + 'static> CellModelFactory
    for EmbeddedCellModelFactory<A, C>
{
    fn bind(
        &self,
        execution: &WorkbenchExecutionId,
        principal: PrincipalId,
        descriptor: &ActorDescriptor,
        _context: Option<Arc<dyn exomonad_actor::HostedContextBinding>>,
    ) -> Arc<dyn CellModelBinding> {
        let selection = match self.selected_transport(descriptor) {
            Ok(selection) => selection,
            Err(reason) => return Arc::new(RefusedCellModelBinding(reason)),
        };
        Arc::new(EmbeddedCellModelBinding(Arc::new(
            CellModelService::<A, C>::new(
                self.runtime.clone(),
                principal,
                execution.as_str().to_owned(),
                self.store.clone(),
                self.scheduler.clone(),
                ModelPolicy {
                    limits: Limits::default(),
                },
                selection,
            ),
        )))
    }
}

struct EmbeddedCellModelBinding<A, C>(Arc<CellModelService<A, C>>);
impl<A: Auth + 'static, C: ResponsesTransport + 'static> CellModelBinding
    for EmbeddedCellModelBinding<A, C>
{
    fn prepare(
        &self,
        request: ModelReq,
        principal: PrincipalId,
        table: DataConTable,
    ) -> DeferredEffect {
        let service = self.0.clone();
        DeferredEffect::blocking(move || {
            let json = |value: &tidepool_bridge::HaskellValue| {
                tidepool_runtime::value_to_json(value, &table, 0)
            };
            // Responses retain the schema-owned failure and original result shape.
            // The actor resumes the original hole under its observed constructor table.
            Ok(match request {
                ModelReq::ModelStartWith(family, request) => {
                    Response::new(service.start(principal, family.into(), json(&request)))
                }
                ModelReq::ModelResumeWith(family, invocation, call, answer) => Response::new(
                    service.resume(principal, family.into(), &invocation, &call, json(&answer)),
                ),
                ModelReq::ModelAnnotateWith(family, invocation, operation, annotation) => {
                    Response::new(service.annotate(
                        principal,
                        family.into(),
                        &invocation,
                        &operation,
                        json(&annotation),
                    ))
                }
                ModelReq::ModelCloseWith(family, invocation) => {
                    Response::new(service.close(principal, family.into(), &invocation))
                }
            })
        })
    }

    fn begin_request_budget(&self) {
        self.0.begin_request_budget();
    }

    fn cancel(&self) {
        self.0.cancel();
    }
    fn settle(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<(), tidepool_effect::error::EffectError>> {
        let service = self.0.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || service.settle())
                .await
                .map_err(|error| tidepool_effect::error::EffectError::Handler(error.to_string()))?
                .map_err(|error| {
                    tidepool_effect::error::EffectError::Handler(format!(
                        "model settlement failed: {error:?}"
                    ))
                })
        })
    }
}

struct RefusedCellModelBinding(String);
impl CellModelBinding for RefusedCellModelBinding {
    fn prepare(&self, request: ModelReq, _: PrincipalId, _: DataConTable) -> DeferredEffect {
        let reason = self.0.clone();
        DeferredEffect::blocking(move || {
            let error =
                tidepool_handlers::handlers::model::ModelBoundaryError::ModelRejected(reason);
            Ok(match request {
                ModelReq::ModelCloseWith(..) => Response::new(Err::<(), _>(error)),
                _ => Response::new(Err::<serde_json::Value, _>(error)),
            })
        })
    }
    fn begin_request_budget(&self) {}
    fn cancel(&self) {}
    fn settle(
        &self,
    ) -> futures_util::future::BoxFuture<'_, Result<(), tidepool_effect::error::EffectError>> {
        Box::pin(async { Ok(()) })
    }
}

pub(super) fn admitted_factory(service: &EmbeddedService) -> Arc<dyn CellModelFactory> {
    #[cfg(test)]
    if let Some(transport) = service.test_transport() {
        return Arc::new(EmbeddedCellModelFactory::<RunAuth, _>::new(
            service.runtime.store(),
            service.runtime.scheduler(),
            service
                .runtime
                .model_catalog()
                .map(|models| models.catalog.clone()),
            move |_| Ok(transport.clone()),
        ));
    }
    admitted_runtime_factory(&service.runtime)
}

fn admitted_runtime_factory(
    runtime: &EmbeddedHarnessRuntime,
) -> Arc<EmbeddedCellModelFactory<RunAuth, harness::transport::ResponsesClient<RunAuth>>> {
    let models = runtime.model_catalog();
    let providers = models.map(|models| models.providers.clone());
    Arc::new(EmbeddedCellModelFactory::new(
        runtime.store(),
        runtime.scheduler(),
        models.map(|models| models.catalog.clone()),
        move |provider| {
            let auth = providers
                .as_ref()
                .and_then(|providers| providers.get(provider))
                .ok_or("model provider is unavailable")?;
            Ok(harness::transport::ResponsesClient::new(auth.clone()))
        },
    ))
}

fn admitted_catalog_model<'a>(
    catalog: &'a ResolvedCatalog,
    permissions: &ModelPermissions,
    selection: &tidepool_bridge_effects::ModelSelectionEnvelope,
) -> Result<&'a ResolvedModel, String> {
    if selection.catalog_identity != catalog.identity {
        return Err("model choice belongs to another frozen catalog".into());
    }
    let selected = catalog
        .models
        .get(&selection.key)
        .ok_or("model is not admitted by this profile")?;
    if !selected.allowed_efforts.contains(&selection.reasoning) {
        return Err("model effort is not admitted by this profile".into());
    }
    let identity = AdmittedModelIdentity::new(
        catalog.identity.clone(),
        selection.key.clone(),
        selected.provider.clone(),
        selected.model.clone(),
    )
    .map_err(|error| error.to_string())?;
    if !permissions.permits(
        exomonad_tool::ModelOperation::ModelCall,
        &identity,
        selection.reasoning,
    ) {
        return Err("model call is not permitted for this actor".into());
    }
    Ok(selected)
}

#[cfg(test)]
mod tests;
