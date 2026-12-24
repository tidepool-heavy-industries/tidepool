//! Durable attachment belongs to the existing journal, Store and retained run
//! lease. This adapter carries their authority across the attachment barrier.

use super::{HostIncarnationLease, StartupRecoveryRefusal};
use exomonad_actor::{DurableActorApplication, DurableActorRecord, RootStartupManifestPin};

#[derive(Clone, Copy, Debug)]
pub(super) enum RecoveryStore {
    Notebook,
    Conversation,
}

impl RecoveryStore {
    fn path(self, run_root: &Path) -> PathBuf {
        match self {
            Self::Notebook => super::root_declaration_recovery::store_path(run_root),
            Self::Conversation => run_root.join("harness/store.sqlite"),
        }
    }

    /// Both a missing file and an open database without its owner must
    /// satisfy the same journal evidence. Before the first bound application
    /// the two stores can have advanced independently.
    fn issued_on(self, chain: &[&DurableActorRecord]) -> bool {
        chain.iter().any(|record| {
            record
                .application
                .as_ref()
                .is_some_and(|app| app.conversation.is_some())
                || record.startup.as_ref().is_some_and(|intent| match self {
                    Self::Notebook => intent.manifest.is_some(),
                    Self::Conversation => intent.store_predecessor.is_some(),
                })
        })
    }

    fn existing_file(self, run_root: &Path) -> std::io::Result<Option<PathBuf>> {
        let path = self.path(run_root);
        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_file() => Ok(Some(path)),
            Ok(_) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "recovery store is not a regular file",
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn missing(self, run_root: &Path) -> StartupRecoveryRefusal {
        StartupRecoveryRefusal::MissingIssuedRecoveryStore {
            store: self,
            path: self.path(run_root),
        }
    }
}

impl std::fmt::Display for RecoveryStore {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Notebook => "public recovery domain",
            Self::Conversation => "conversation",
        })
    }
}

/// Immutable observations made before opening either mutable recovery store.
/// Admission revalidates the exact manifest pin after compiler preparation.
pub(super) struct ObservedStartupRecovery {
    application: Option<DurableActorApplication>,
    pub(super) manifest: Option<(ActorRef, RootStartupManifestPin)>,
}

pub(super) async fn observe_boot(
    journal: &ActorRecoveryJournal,
    run_root: &Path,
    lease: &HostIncarnationLease,
) -> Result<ObservedStartupRecovery, Box<dyn std::error::Error>> {
    if !lease.owns_run(run_root)? {
        return Err("startup binding lacks its exact run lease".into());
    }
    let records = journal.validated_records().await?;
    let chain = super::root_startup_chain(&records)?;
    let application = if let Some(head) = chain.first() {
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
            return Err(StartupRecoveryRefusal::InterruptedInitialContext {
                actor: head.admission.actor,
            }
            .into());
        }
        Some(
            head.application
                .clone()
                .ok_or("root startup application is absent")?,
        )
    } else {
        None
    };
    if RecoveryStore::Conversation.issued_on(&chain)
        && RecoveryStore::Conversation
            .existing_file(run_root)?
            .is_none()
    {
        return Err(RecoveryStore::Conversation.missing(run_root).into());
    }
    // A domain attach may create the first empty domain. Resolve the retained
    // selection before that is possible, including after an interrupted transfer.
    let mut manifest = None;
    if let Some(path) = RecoveryStore::Notebook.existing_file(run_root)? {
        for record in &chain {
            let actor = record.admission.actor;
            let owner = tidepool_runtime::session::RecoveryPublicOwner::new(
                &super::root_declaration_recovery::root_path(),
                actor.incarnation.0,
            )
            .ok_or("root startup owner has no incarnation")?;
            if let Some(pin) = RootStartupManifestPin::observe_for_actor(&path, &owner)? {
                manifest = Some((actor, pin));
                break;
            }
        }
    }
    if manifest.is_none() && RecoveryStore::Notebook.issued_on(&chain) {
        return Err(RecoveryStore::Notebook.missing(run_root).into());
    }
    Ok(ObservedStartupRecovery {
        application,
        manifest,
    })
}

impl ObservedStartupRecovery {
    /// A crash may leave the notebook, journal and conversation on different
    /// predecessors. Keep the exact actor whose binding the Store confirmed.
    pub(super) fn store_owner(
        &self,
        store: &harness::store::Store,
        run_root: &Path,
        records: &[DurableActorRecord],
    ) -> Result<Option<ActorRef>, Box<dyn std::error::Error>> {
        let chain = super::root_startup_chain(records)?;
        for record in &chain {
            let actor = record.admission.actor;
            if store.embedded_binding_matches(&host_identity(run_root, "/root", actor))? {
                if self.manifest.is_none() {
                    return Err("root Store binding has no retained public manifest".into());
                }
                return Ok(Some(actor));
            }
        }
        if store
            .agent(&harness::model::AgentPath("/root".into()))?
            .is_some()
        {
            return Err("root Store owner is outside the exact startup chain".into());
        }
        if RecoveryStore::Conversation.issued_on(&chain) {
            return Err(RecoveryStore::Conversation.missing(run_root).into());
        }
        Ok(None)
    }

    pub(super) fn validate_manifest(
        &self,
        library: &tidepool_runtime::session::SessionLib,
        binding_path: &Path,
        accepted_source: Option<&str>,
    ) -> Result<Option<tidepool_runtime::session::RecoveryPublicOwner>, Box<dyn std::error::Error>>
    {
        if let Some(application) = &self.application {
            if application.accepted_source.as_deref() != accepted_source
                || application.binding_path != binding_path
            {
                return Err("root startup changed its accepted source or binding path".into());
            }
        }
        if let Some((_, pin)) = &self.manifest {
            if !library.validate_recovered_public_owner(&pin.public_owner.owner)? {
                return Err("root startup lost its selected public owner".into());
            }
            return Ok(Some(pin.public_owner.owner.clone()));
        }
        if library.recovered_domain_presence()?
            == tidepool_runtime::session::RecoveredDomainPresence::Published
        {
            return Err("root recovery domain owner is outside the exact startup chain".into());
        }
        Ok(None)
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
                super::embedded_recovery_tests::StartupCheckpoint::Store.reached();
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
