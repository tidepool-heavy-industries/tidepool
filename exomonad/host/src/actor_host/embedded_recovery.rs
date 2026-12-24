//! Durable attachment belongs to the existing journal, Store and retained run
//! lease. This adapter carries their authority across the attachment barrier.

use super::HostIncarnationLease;

pub(super) struct EmbeddedStartupRecovery {
    pub(super) lease: Arc<HostIncarnationLease>,
    pub(super) journal: Arc<ActorRecoveryJournal>,
    pub(super) store: Arc<harness::store::Store>,
    pub(super) root_binding_path: PathBuf,
    pub(super) manifest: Option<(ActorRef, exomonad_actor::RootStartupManifestPin)>,
}
/// Observe retained prerequisites before opening either mutable recovery store.
pub(super) async fn observe_boot(
    journal: &ActorRecoveryJournal,
    run_root: &Path,
) -> Result<Vec<exomonad_actor::DurableActorRecord>, Box<dyn std::error::Error>> {
    let records = journal.validated_records().await?;
    if let Some(head) = super::latest_durable_root_application(&records)? {
        if journal
            .initial_context(head.admission.actor)
            .await?
            .is_some_and(|initial| {
                matches!(
                    initial.state,
                    exomonad_actor::InitialContextState::Preparing
                        | exomonad_actor::InitialContextState::RecoveryRequired { .. }
                )
            })
        {
            return Err(super::StartupRecoveryRefusal::InterruptedInitialContext {
                actor: head.admission.actor,
            }
            .into());
        }
    }
    let chain = super::root_startup_chain(&records)?;
    let native_issued = chain.iter().any(|record| {
        record
            .startup
            .as_ref()
            .is_some_and(|intent| intent.manifest.is_some())
            || record
                .application
                .as_ref()
                .is_some_and(|application| application.conversation.is_some())
    });
    let conversation_issued = chain.iter().any(|record| {
        record
            .startup
            .as_ref()
            .is_some_and(|intent| intent.store_predecessor.is_some())
            || record
                .application
                .as_ref()
                .is_some_and(|application| application.conversation.is_some())
    });
    for (issued, path) in [
        (
            native_issued,
            super::root_declaration_recovery::store_path(run_root),
        ),
        (conversation_issued, run_root.join("harness/store.sqlite")),
    ] {
        if !issued {
            continue;
        }
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => {}
            Ok(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "issued recovery store is not a regular file",
                )
                .into())
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(
                    super::StartupRecoveryRefusal::MissingIssuedRecoveryStore { path }.into(),
                );
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(records)
}

impl EmbeddedStartupRecovery {
    /// Pair the boot owner's captured journal prefix with its compiler adapter.
    pub(super) fn observe_manifest(
        &mut self,
        records: Vec<exomonad_actor::DurableActorRecord>,
    ) -> ObservedStartupRecovery<'_> {
        ObservedStartupRecovery {
            startup: self,
            records,
        }
    }

    pub(super) async fn intent(
        &self,
        run_root: &Path,
        actor: ActorRef,
        accepted_source: Option<String>,
        bootstrap_identity: String,
    ) -> Result<exomonad_actor::RootStartupIntent, Box<dyn std::error::Error>> {
        let records = self.journal.validated_records().await?;
        let head = super::latest_durable_root_application(&records)?;
        let mut store_predecessor = None;
        for record in super::root_startup_chain(&records)? {
            let identity = host_identity(run_root, "/root", record.admission.actor);
            if self.store.embedded_binding_matches(&identity)? {
                store_predecessor = Some(conversation(&identity));
                break;
            }
        }
        if store_predecessor.is_none()
            && self
                .store
                .agent(&harness::model::AgentPath("/root".into()))?
                .is_some()
        {
            return Err("root Store owner is outside the exact startup chain".into());
        }
        if store_predecessor.is_some() && self.manifest.is_none() {
            return Err("root Store binding has no retained public manifest".into());
        }
        Ok(exomonad_actor::RootStartupIntent {
            bootstrap_identity,
            predecessor: head.map(|record| record.admission.actor),
            manifest_predecessor: self.manifest.as_ref().map(|(actor, _)| *actor),
            manifest: self.manifest.as_ref().map(|(_, pin)| pin.clone()),
            store_predecessor,
            binding_path: self.root_binding_path.clone(),
            accepted_source,
            conversation: conversation(&host_identity(run_root, "/root", actor)),
        })
    }
}
/// Owner-observed journal facts paired with their startup adapter. These
/// observations select a retained manifest; they do not authorize its successor.
pub(super) struct ObservedStartupRecovery<'a> {
    startup: &'a mut EmbeddedStartupRecovery,
    records: Vec<exomonad_actor::DurableActorRecord>,
}

impl ObservedStartupRecovery<'_> {
    /// Runtime validates the manifest against the journal snapshot obtained
    /// before compiler preparation, without calling the async journal owner.
    pub(super) fn validate_manifest(
        self,
        library: &tidepool_runtime::session::SessionLib,
        run_root: &Path,
        accepted_source: Option<&str>,
    ) -> Result<Option<tidepool_runtime::session::RecoveryPublicOwner>, Box<dyn std::error::Error>>
    {
        if !self.startup.lease.owns_run(run_root)? {
            return Err("startup binding lacks its exact run lease".into());
        }
        let records = &self.records;
        if let Some(head) = super::latest_durable_root_application(records)? {
            let application = head
                .application
                .as_ref()
                .ok_or("root startup application is absent")?;
            if application.accepted_source.as_deref() != accepted_source
                || application.binding_path != self.startup.root_binding_path
            {
                return Err("root startup changed its accepted source or binding path".into());
            }
        }
        let path = super::root_declaration_recovery::store_path(run_root);
        if library.recovered_domain_presence()?
            != tidepool_runtime::session::RecoveredDomainPresence::Published
        {
            if super::root_startup_chain(records)?.iter().any(|record| {
                record
                    .startup
                    .as_ref()
                    .is_some_and(|intent| intent.manifest.is_some())
                    || record
                        .application
                        .as_ref()
                        .is_some_and(|application| application.conversation.is_some())
            }) {
                return Err("root startup lost its retained public recovery domain".into());
            }
            return Ok(None);
        }
        for record in super::root_startup_chain(records)? {
            let owner = tidepool_runtime::session::RecoveryPublicOwner::new(
                &super::root_declaration_recovery::root_path(),
                record.admission.actor.incarnation.0,
            )
            .ok_or("root startup owner has no incarnation")?;
            let Some(pin) =
                exomonad_actor::RootStartupManifestPin::observe_for_actor(&path, &owner)?
            else {
                continue;
            };
            if library.validate_recovered_public_owner(&pin.public_owner.owner)? {
                let predecessor = pin.public_owner.owner.clone();
                self.startup.manifest = Some((record.admission.actor, pin));
                return Ok(Some(predecessor));
            }
        }
        Err("root recovery domain owner is outside the exact startup chain".into())
    }
}
use exomonad_actor::{
    ActorRecoveryJournal, ActorRef, ApplicationConversation, DurableRootSuccessorAdmission,
};
use harness::embedding::{BindingInitialAuthority, BindingSuccessorAuthority, HostIdentity};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) fn conversation(identity: &HostIdentity) -> ApplicationConversation {
    ApplicationConversation::Embedded {
        run: identity.run.clone(),
        agent_path: identity.actor.0.clone(),
        incarnation: identity.incarnation.clone(),
    }
}

pub(super) struct EmbeddedApplicationRecovery {
    pub(super) lease: Arc<HostIncarnationLease>,
    pub(super) journal: Arc<ActorRecoveryJournal>,
    pub(super) run_root: PathBuf,
    pub(super) root: ActorRef,
    pub(super) root_binding_path: PathBuf,
    pub(super) accepted_source: Option<String>,
    pub(super) root_attachment: super::embedded_harness::RootAttachment,
}
impl EmbeddedApplicationRecovery {
    pub(super) async fn prepare(
        &self,
        actor: ActorRef,
        identity: &HostIdentity,
    ) -> Result<(), String> {
        if !self
            .lease
            .owns_run(&self.run_root)
            .map_err(|error| error.to_string())?
            || identity.run != super::runtime_namespace(&self.run_root)
            || identity.incarnation != actor.incarnation.0.to_string()
        {
            return Err("embedded application does not belong to its retained run/actor".into());
        }
        let binding_path = if actor == self.root {
            self.root_binding_path.clone()
        } else {
            self.run_root
                .join(format!("{}-{}", actor.id.0, actor.incarnation.0))
                .join("binding.json")
        };
        self.journal
            .prepare_application_with_intent(
                actor,
                binding_path,
                self.accepted_source.clone(),
                Some(conversation(identity)),
            )
            .await
            .map_err(|error| error.to_string())
    }
    pub(super) async fn bind(
        &self,
        actor: ActorRef,
        identity: &HostIdentity,
        store: &harness::store::Store,
    ) -> Result<(), String> {
        self.prepare(actor, identity).await?;
        if !store
            .embedded_binding_matches(identity)
            .map_err(|error| error.to_string())?
        {
            return Err("embedded application has no exact durable Store binding".into());
        }
        self.journal
            .bind_application_conversation(actor, conversation(identity))
            .await
            .map(|_ack| ())
            .map_err(|error| error.to_string())
    }
}

pub(super) struct EmbeddedBindingSuccessorAuthority {
    pub(super) lease: Arc<HostIncarnationLease>,
    pub(super) run_root: PathBuf,
    pub(super) admission: Arc<DurableRootSuccessorAdmission>,
}
impl BindingSuccessorAuthority for EmbeddedBindingSuccessorAuthority {
    fn validate_successor(
        &self,
        predecessor: &HostIdentity,
        successor: &HostIdentity,
    ) -> Result<bool, String> {
        Ok(self
            .lease
            .owns_run(&self.run_root)
            .map_err(|error| error.to_string())?
            && predecessor.run == super::runtime_namespace(&self.run_root)
            && self
                .admission
                .validate_embedded_binding(
                    &self.run_root,
                    &conversation(predecessor),
                    &conversation(successor),
                )
                .map_err(|error| error.to_string())?)
    }
}

pub(super) fn host_identity(run_root: &Path, path: &str, actor: ActorRef) -> HostIdentity {
    HostIdentity {
        run: super::runtime_namespace(run_root),
        actor: harness::model::AgentPath(path.into()),
        incarnation: actor.incarnation.0.to_string(),
    }
}

pub(super) fn identity_from_conversation(
    value: &ApplicationConversation,
) -> Result<HostIdentity, String> {
    match value {
        ApplicationConversation::Embedded {
            run,
            agent_path,
            incarnation,
        } => Ok(HostIdentity {
            run: run.clone(),
            actor: harness::model::AgentPath(agent_path.clone()),
            incarnation: incarnation.clone(),
        }),
        _ => Err("root startup requires its exact Embedded conversation".into()),
    }
}

/// The lifecycle retains the affine claim while this adapter commits the Store
/// binding and records its exact journal acknowledgement.
pub(super) enum EmbeddedBindingOrigin {
    Fresh,
    Successor(Arc<DurableRootSuccessorAdmission>),
}

pub(super) struct EmbeddedRootBinding {
    pub(super) lease: Arc<HostIncarnationLease>,
    pub(super) journal: Arc<ActorRecoveryJournal>,
    pub(super) store: Arc<harness::store::Store>,
    pub(super) run_root: PathBuf,
    pub(super) intent: exomonad_actor::RootStartupIntent,
    pub(super) origin: EmbeddedBindingOrigin,
}

impl exomonad_actor::RootBindingAdapter for EmbeddedRootBinding {
    fn bind<'a>(
        &'a self,
        claim: &'a exomonad_actor::RootBindingOperationClaim,
    ) -> futures_util::future::BoxFuture<
        'a,
        Result<exomonad_actor::JournalApplicationBindingAck, String>,
    > {
        Box::pin(async move {
            let actor = claim.successor_actor();
            let identity = host_identity(&self.run_root, "/root", actor);
            if !claim.journal_matches(&self.journal)
                || self.intent.conversation != conversation(&identity)
            {
                return Err("binding differs from its issued lifecycle operation".into());
            }
            let admission = match &self.origin {
                EmbeddedBindingOrigin::Fresh => {
                    if claim.predecessor_owner().is_ok()
                        || self.intent.manifest_predecessor.is_some()
                        || self.intent.store_predecessor.is_some()
                    {
                        return Err("fresh binding carries successor evidence".into());
                    }
                    None
                }
                EmbeddedBindingOrigin::Successor(admission) => {
                    if !admission
                        .validate_binding_claim(&self.run_root, claim)
                        .map_err(|e| e.to_string())?
                    {
                        return Err(
                            "successor binding differs from certified native placement".into()
                        );
                    }
                    Some(Arc::clone(admission))
                }
            };
            // No journal request runs while the synchronous Store transaction
            // owns its connection. The retained lifecycle claim prevents a later
            // successor from invalidating this admitted transition.
            if self.intent.store_predecessor.is_none() {
                let records = self
                    .journal
                    .validated_records()
                    .await
                    .map_err(|e| e.to_string())?;
                let head =
                    super::latest_durable_root_application(&records).map_err(|e| e.to_string())?;
                if !head.is_some_and(|record| {
                    record.admission.actor == actor
                        && record.terminal.is_none()
                        && record.startup.as_ref() == Some(&self.intent)
                        && record
                            .application
                            .as_ref()
                            .is_some_and(|application| application.conversation.is_none())
                }) {
                    return Err(
                        "initial Store binding differs from admitted successor intent".into(),
                    );
                }
            }
            let lease = Arc::clone(&self.lease);
            let run_root = self.run_root.clone();
            let store = Arc::clone(&self.store);
            let predecessor = self.intent.store_predecessor.clone();
            tokio::task::spawn_blocking(move || -> Result<(), String> {
                #[cfg(test)]
                let _uncertain_reader = super::embedded_recovery_tests::uncertain_store_reader();
                if let Some(predecessor) = predecessor {
                    let predecessor = identity_from_conversation(&predecessor)?;
                    let admission =
                        admission.ok_or("Store successor lacks native successor evidence")?;
                    let authority = EmbeddedBindingSuccessorAuthority {
                        lease,
                        run_root,
                        admission,
                    };
                    store
                        .transfer_embedded_binding(&predecessor, &identity, &authority)
                        .map_err(|e| e.to_string())?;
                } else {
                    let authority = ClaimedInitialBinding {
                        lease,
                        run_root,
                        identity: identity.clone(),
                    };
                    store
                        .bind_initial_embedded_binding(&identity, None, &authority)
                        .map_err(|e| e.to_string())?;
                }
                if !store
                    .embedded_binding_matches(&identity)
                    .map_err(|e| e.to_string())?
                {
                    return Err("successor Store binding differs after durable commit".into());
                }
                #[cfg(test)]
                super::embedded_recovery_tests::startup_checkpoint("store");
                Ok(())
            })
            .await
            .map_err(|e| format!("successor Store binding task failed: {e}"))??;
            self.journal
                .bind_application_conversation(actor, self.intent.conversation.clone())
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// Constructed only after journal evidence is checked under a lifecycle claim.
struct ClaimedInitialBinding {
    lease: Arc<HostIncarnationLease>,
    run_root: PathBuf,
    identity: HostIdentity,
}
impl BindingInitialAuthority for ClaimedInitialBinding {
    fn validate_initial_binding(&self, identity: &HostIdentity) -> Result<bool, String> {
        Ok(identity == &self.identity
            && self
                .lease
                .owns_run(&self.run_root)
                .map_err(|e| e.to_string())?)
    }
}
