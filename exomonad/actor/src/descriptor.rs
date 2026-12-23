use std::borrow::Cow;

use tidepool_effect::{EffectRunPolicy, LivePayloadPolicy};

use crate::{ActorCapabilities, ActorPlacement, ActorRef, ActorSessionContext, ActorSourceImports};

/// The host or lineage owner chooses persistence independently of actor names
/// and paths. Durable actors require an initialized public surface before use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ActorPersistencePolicy {
    #[default]
    Ephemeral,
    Durable,
}

type PromptComposition = dyn Fn(
        ActorRef,
        &ActorCapabilities,
        Option<&str>,
        &[exomonad_tool::HostedTool],
        &crate::ActorRuntimeObservationHandle,
    ) -> Result<tidepool_runtime::session::ComposedPromptSnapshot, String>
    + Send
    + Sync;

#[derive(Clone)]
struct PromptComposer(std::sync::Arc<PromptComposition>);
impl std::fmt::Debug for PromptComposer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PromptComposer")
    }
}
impl PartialEq for PromptComposer {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for PromptComposer {}

type PromptReloadPreparation = dyn Fn(
        ActorRef,
        &ActorCapabilities,
        Option<&str>,
        &[exomonad_tool::HostedTool],
        &crate::ActorRuntimeObservationHandle,
    ) -> Result<(), String>
    + Send
    + Sync;

#[derive(Clone)]
struct PromptReloadPreparer(std::sync::Arc<PromptReloadPreparation>);
impl std::fmt::Debug for PromptReloadPreparer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PromptReloadPreparer")
    }
}
impl PartialEq for PromptReloadPreparer {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for PromptReloadPreparer {}

/// Immutable execution attributes selected before an actor is spawned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorDescriptor {
    source_dependency: crate::resident_workbench::generation_admission::SourceDependency,
    label: Option<String>,
    effect_policy: EffectRunPolicy,
    live_payload: LivePayloadPolicy,
    placement: ActorPlacement,
    source_imports: ActorSourceImports,
    capabilities: ActorCapabilities,
    creator: Option<ActorRef>,
    supervisor_parent: Option<ActorRef>,
    context_parent: Option<ActorRef>,
    actor_path: Option<tidepool_repr::ActorPath>,
    persistence_policy: ActorPersistencePolicy,
    reasoning: Option<crate::Reasoning>,
    model: Option<crate::Model>,
    instructions: Option<String>,
    composed_prompts: Option<tidepool_runtime::session::ComposedPromptSnapshot>,
    prompt_composer: Option<PromptComposer>,
    prompt_reload_preparer: Option<PromptReloadPreparer>,
    fork_budget: Option<(i64, i64)>,
    checkpoint_boundary: Option<crate::ContextCheckpointBoundary>,
    checkpoint_token: Option<String>,
    source_layer: std::sync::Arc<[std::path::PathBuf]>,
}

impl ActorDescriptor {
    #[must_use]
    pub fn new(label: impl Into<String>, placement: ActorPlacement) -> Self {
        Self::new_optional(Some(label.into()), placement)
    }

    #[must_use]
    pub(crate) fn new_optional(label: Option<String>, placement: ActorPlacement) -> Self {
        Self {
            source_dependency:
                crate::resident_workbench::generation_admission::SourceDependency::Unqualified,
            label,
            effect_policy: EffectRunPolicy::HandleOrSuspend,
            live_payload: LivePayloadPolicy::HASKELL_EFFECT_VALUE,
            placement,
            source_imports: ActorSourceImports::default(),
            capabilities: ActorCapabilities::default(),
            creator: None,
            supervisor_parent: None,
            context_parent: None,
            actor_path: None,
            persistence_policy: ActorPersistencePolicy::Ephemeral,
            reasoning: None,
            model: None,
            instructions: None,
            composed_prompts: None,
            prompt_composer: None,
            prompt_reload_preparer: None,
            fork_budget: None,
            checkpoint_boundary: None,
            checkpoint_token: None,
            source_layer: std::sync::Arc::from([]),
        }
    }

    #[must_use]
    pub fn with_composed_prompts(
        mut self,
        prompts: tidepool_runtime::session::ComposedPromptSnapshot,
    ) -> Self {
        self.composed_prompts = Some(prompts);
        self.prompt_composer = None;
        self
    }

    #[must_use]
    pub fn composed_prompts(&self) -> Option<&tidepool_runtime::session::ComposedPromptSnapshot> {
        self.composed_prompts.as_ref()
    }

    #[must_use]
    pub fn with_prompt_composer(
        mut self,
        compose: impl Fn(
                ActorRef,
                &ActorCapabilities,
                Option<&str>,
                &[exomonad_tool::HostedTool],
                &crate::ActorRuntimeObservationHandle,
            ) -> Result<tidepool_runtime::session::ComposedPromptSnapshot, String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.composed_prompts = None;
        self.prompt_composer = Some(PromptComposer(std::sync::Arc::new(compose)));
        self
    }

    /// Install immutable host authority for future source-stage composition.
    /// This callback registers preparation capability without rendering prompts.
    #[must_use]
    pub fn with_prompt_reload_preparer(
        mut self,
        prepare: impl Fn(
                ActorRef,
                &ActorCapabilities,
                Option<&str>,
                &[exomonad_tool::HostedTool],
                &crate::ActorRuntimeObservationHandle,
            ) -> Result<(), String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        self.prompt_reload_preparer = Some(PromptReloadPreparer(std::sync::Arc::new(prepare)));
        self
    }

    /// Both fresh startup and recovery prepare future reloads. Recovery selects
    /// its persisted instructions separately and never invokes the composer.
    pub fn prepare_prompt_reload(
        &self,
        actor: ActorRef,
        tools: &[exomonad_tool::HostedTool],
        observation: &crate::ActorRuntimeObservationHandle,
    ) -> Result<(), String> {
        match &self.prompt_reload_preparer {
            Some(prepare) => (prepare.0)(
                actor,
                &self.capabilities,
                self.instructions.as_deref(),
                tools,
                observation,
            ),
            None => Ok(()),
        }
    }

    pub fn compose_prompts(
        &self,
        actor: ActorRef,
        tools: &[exomonad_tool::HostedTool],
        observation: &crate::ActorRuntimeObservationHandle,
    ) -> Result<Option<tidepool_runtime::session::ComposedPromptSnapshot>, String> {
        match &self.prompt_composer {
            Some(compose) => (compose.0)(
                actor,
                &self.capabilities,
                self.instructions.as_deref(),
                tools,
                observation,
            )
            .map(Some),
            None => Ok(self.composed_prompts.clone()),
        }
    }

    #[must_use]
    pub fn authored_label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    #[must_use]
    pub fn display_label(&self) -> Cow<'_, str> {
        match &self.label {
            Some(label) => Cow::Borrowed(label),
            None => self
                .actor_path
                .as_ref()
                .map_or(Cow::Borrowed(""), |path| Cow::Owned(path.to_string())),
        }
    }

    #[must_use]
    pub fn persistence_policy(&self) -> ActorPersistencePolicy {
        self.persistence_policy
    }

    #[must_use]
    pub fn with_persistence_policy(mut self, policy: ActorPersistencePolicy) -> Self {
        self.persistence_policy = policy;
        self
    }

    #[must_use]
    pub fn model(&self) -> Option<&crate::Model> {
        self.model.as_ref()
    }

    #[must_use]
    pub fn model_name(&self) -> Option<&str> {
        self.model.as_ref().map(crate::Model::value)
    }

    #[must_use]
    pub fn with_model(mut self, model: Option<crate::Model>) -> Self {
        self.model = model;
        self
    }

    /// Authored behavior; does not grant runtime authority.
    #[must_use]
    pub fn instructions(&self) -> Option<&str> {
        self.instructions.as_deref()
    }

    #[must_use]
    pub fn with_instructions(mut self, instructions: Option<String>) -> Self {
        self.instructions = instructions;
        self
    }

    #[must_use]
    pub fn reasoning(&self) -> Option<crate::Reasoning> {
        self.reasoning
    }

    pub(crate) fn fork_budget(&self) -> Option<(i64, i64)> {
        self.fork_budget
    }

    pub(crate) fn with_fork_budget(mut self, budget: Option<(i64, i64)>) -> Self {
        self.fork_budget = budget;
        self
    }

    #[must_use]
    pub fn checkpoint_boundary(&self) -> Option<&crate::ContextCheckpointBoundary> {
        self.checkpoint_boundary.as_ref()
    }

    pub fn checkpoint_token(&self) -> Option<&str> {
        self.checkpoint_token.as_deref()
    }

    pub(crate) fn with_checkpoint_token(mut self, token: Option<String>) -> Self {
        self.checkpoint_token = token;
        self
    }

    #[must_use]
    pub(crate) fn with_checkpoint_boundary(
        mut self,
        boundary: Option<crate::ContextCheckpointBoundary>,
    ) -> Self {
        self.checkpoint_boundary = boundary;
        self
    }

    #[must_use]
    pub fn with_reasoning(mut self, reasoning: Option<crate::Reasoning>) -> Self {
        self.reasoning = reasoning;
        self
    }

    #[must_use]
    pub fn capabilities(&self) -> &ActorCapabilities {
        &self.capabilities
    }

    #[must_use]
    pub fn with_capabilities(mut self, capabilities: ActorCapabilities) -> Self {
        self.capabilities = capabilities;
        self
    }

    /// Root identity follows ancestry, independently of available effects.
    #[must_use]
    pub fn is_root(&self) -> bool {
        self.creator.is_none()
            && self.supervisor_parent.is_none()
            && self.context_parent.is_none()
            && self.actor_path.as_ref().is_some_and(
                |path| matches!(path.segments(), [segment] if segment.as_str() == "root"),
            )
    }

    #[must_use]
    pub fn context_parent(&self) -> Option<ActorRef> {
        self.context_parent
    }

    /// The actor that owns this actor's lifecycle, whether or not model
    /// context was inherited from it.
    #[must_use]
    pub fn supervisor_parent(&self) -> Option<ActorRef> {
        self.supervisor_parent
    }

    #[must_use]
    pub fn creator(&self) -> Option<ActorRef> {
        self.creator
    }

    #[must_use]
    pub fn with_creator(mut self, actor: ActorRef) -> Self {
        self.creator = Some(actor);
        self
    }

    #[must_use]
    pub fn with_supervisor_parent(mut self, parent: impl Into<Option<ActorRef>>) -> Self {
        self.supervisor_parent = parent.into();
        self
    }

    #[must_use]
    pub fn with_context_parent(mut self, parent: ActorRef) -> Self {
        self.context_parent = Some(parent);
        self
    }

    #[must_use]
    pub fn actor_path(&self) -> Option<&tidepool_repr::ActorPath> {
        self.actor_path.as_ref()
    }

    /// Canonical identity is independent of the authored descriptive label.
    #[must_use]
    pub fn with_actor_path(mut self, path: tidepool_repr::ActorPath) -> Self {
        self.actor_path = Some(path);
        self
    }

    #[must_use]
    pub fn effect_policy(&self) -> EffectRunPolicy {
        self.effect_policy
    }

    #[must_use]
    pub fn live_payload_policy(&self) -> LivePayloadPolicy {
        self.live_payload
    }

    pub(crate) fn set_lexical_scope(&mut self, scope: tidepool_codegen::scope::ScopeId) {
        self.placement.lexical_scope = scope;
    }

    #[must_use]
    pub fn placement(&self) -> ActorPlacement {
        self.placement
    }

    #[must_use]
    pub fn with_source_imports(mut self, source_imports: ActorSourceImports) -> Self {
        self.source_imports = source_imports;
        self
    }

    #[must_use]
    pub fn source_imports(&self) -> &ActorSourceImports {
        &self.source_imports
    }

    /// Give this actor private helper include roots ahead of the shared run
    /// graph. Selected once before the actor is spawned.
    #[must_use]
    pub fn with_source_layer(mut self, layer: Vec<std::path::PathBuf>) -> Self {
        self.source_layer = layer.into();
        self
    }

    /// Replace the placement's lexical scope alone, after construction — for
    /// an eligible `SelectedContext` launch whose entry crosses to a fresh
    /// child session (`crate::resident_actor`'s `try_start_child`, once
    /// `ResidentActorRunner::provision_child_session` has built it): the
    /// scope minted at capture time belonged to the parent's binding table,
    /// never valid on the child's own session, so the child's actual
    /// lexical scope (minted on the child, once it exists) replaces it here
    /// before the actor admits. Every other placement field is unaffected.
    #[must_use]
    pub(crate) fn with_lexical_scope(mut self, scope: tidepool_codegen::scope::ScopeId) -> Self {
        self.placement.lexical_scope = scope;
        self
    }

    /// Replace the placement's session alone — for a launch
    /// `child_session_eligibility` marked eligible for its own machine
    /// (and so already minted a fresh session id for at capture time), but
    /// whose host offers no dedicated-machine primitive at all
    /// (`ResidentActorRunner::supports_child_sessions` false: no factory,
    /// no bootstrap program installed). Falls back to the launching
    /// session exactly as every launch behaved before per-actor machines,
    /// rather than failing the whole launch over a host capability nothing
    /// asked for. The resource scope and lexical scope minted at capture
    /// time are unaffected: for an ordinary (non-context-fork) launch they
    /// were already minted on the checked-out PARENT session, so they stay
    /// valid once the placement's session reverts to match it.
    #[must_use]
    pub(crate) fn with_session(mut self, session: tidepool_repr::SessionId) -> Self {
        self.placement.session = session;
        self
    }

    #[must_use]
    pub fn source_layer(&self) -> &[std::path::PathBuf] {
        &self.source_layer
    }

    /// Reject an inconsistent trusted descriptor before it can issue a compile context.
    pub fn validate_conversation_selection(&self) -> Result<(), String> {
        let Some(permission) = self.capabilities.conversation_permission() else {
            return Ok(());
        };
        if self.model.as_ref() != Some(permission.model().model()) {
            return Err("actor model differs from its fixed conversation permission".into());
        }
        if !self
            .reasoning
            .is_some_and(|reasoning| permission.permits(permission.model(), reasoning))
        {
            return Err(
                "actor requires an explicit effort admitted by its conversation permission".into(),
            );
        }
        Ok(())
    }

    #[must_use]
    pub fn session_context(&self, actor: ActorRef) -> ActorSessionContext {
        ActorSessionContext {
            source_dependency: self.source_dependency.clone(),
            bootstrap_source: None,
            actor,
            placement: self.placement,
            effect_policy: self.effect_policy,
            live_payload: self.live_payload,
            source_imports: self.source_imports.clone(),
            haskell_effects_alias: self.capabilities.haskell_effects_type().into(),
            current_model: self
                .capabilities
                .conversation_permission()
                .zip(self.reasoning)
                .filter(|(permission, reasoning)| {
                    permission.permits(permission.model(), *reasoning)
                })
                .map(|(permission, reasoning)| (permission.model().clone(), reasoning)),
            source_layer: crate::mount::ActorSourceRoots::Deployment(self.source_layer.clone()),
        }
    }

    pub(crate) fn with_source_dependency(
        mut self,
        dependency: crate::resident_workbench::generation_admission::SourceDependency,
    ) -> Self {
        self.source_dependency = dependency;
        self
    }

    pub(crate) fn source_dependency(
        &self,
    ) -> &crate::resident_workbench::generation_admission::SourceDependency {
        &self.source_dependency
    }

    pub(crate) fn admit_dependent_world(
        self,
        parent: crate::resident_workbench::generation_admission::SourcePrerequisite,
    ) -> Self {
        self.with_source_dependency(
            crate::resident_workbench::generation_admission::SourceDependency::World(
                crate::resident_workbench::generation_admission::BootstrapWorld::new(Some(parent)),
            ),
        )
    }

    /// Called by root admission and the independently captured LLM world owner.
    pub(crate) fn admit_independent_world(self) -> Self {
        if matches!(
            self.source_dependency,
            crate::resident_workbench::generation_admission::SourceDependency::World(_)
        ) {
            return self;
        }
        self.with_source_dependency(
            crate::resident_workbench::generation_admission::SourceDependency::World(
                crate::resident_workbench::generation_admission::BootstrapWorld::new(None),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor() -> ActorDescriptor {
        ActorDescriptor::new(
            "an arbitrary human label",
            ActorPlacement {
                session: tidepool_repr::SessionId(1),
                lexical_scope: tidepool_codegen::scope::ScopeId(1),
                resource_scope: tidepool_codegen::suspension::RealmId(1),
            },
        )
    }

    #[test]
    fn current_model_projection_uses_the_fixed_permission_and_explicit_effort() {
        let model = crate::AdmittedModelIdentity::new(
            "catalog".into(),
            "child".into(),
            "provider".into(),
            crate::Model::DeepSeekFlash,
        )
        .unwrap();
        let low = crate::Reasoning::DeepSeekReasoning(crate::DeepSeekReasoning::DeepSeekLow);
        let high = crate::Reasoning::DeepSeekReasoning(crate::DeepSeekReasoning::DeepSeekHigh);
        let permission = crate::ConversationPermission::new(model.clone(), vec![low]).unwrap();
        let descriptor = descriptor()
            .with_model(Some(crate::Model::GeminiArgon))
            .with_capabilities(
                ActorCapabilities::default().with_conversation_permission(Some(permission)),
            );
        let actor = crate::ActorRef::first(crate::ActorId(1));
        assert!(descriptor.validate_conversation_selection().is_err());
        assert!(descriptor.session_context(actor).current_model.is_none());
        assert!(descriptor
            .clone()
            .with_reasoning(Some(high))
            .session_context(actor)
            .current_model
            .is_none());
        assert_eq!(
            descriptor
                .with_model(Some(crate::Model::DeepSeekFlash))
                .with_reasoning(Some(low))
                .session_context(actor)
                .current_model,
            Some((model, low))
        );
    }

    #[test]
    fn reload_preparation_preserves_recovered_prompt_without_composition() {
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };
        let preparations = Arc::new(AtomicUsize::new(0));
        let composed = Arc::new(AtomicUsize::new(0));
        let observed_preparations = preparations.clone();
        let observed_composed = composed.clone();
        let descriptor = descriptor()
            .with_prompt_reload_preparer(move |_, _, _, _, _| {
                observed_preparations.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
            .with_prompt_composer(move |_, _, _, _, _| {
                observed_composed.fetch_add(1, Ordering::SeqCst);
                Ok(tidepool_runtime::session::ComposedPromptSnapshot::capture(
                    "new startup".into(),
                ))
            });
        let actor = ActorRef::first(crate::ActorId(1));
        let observation = crate::ActorRuntimeObservationHandle::default();
        descriptor
            .prepare_prompt_reload(actor, &[], &observation)
            .unwrap();
        assert_eq!(composed.load(Ordering::SeqCst), 0);
        assert_eq!(
            descriptor
                .compose_prompts(actor, &[], &observation)
                .unwrap()
                .unwrap()
                .instructions(),
            "new startup"
        );
        let recovered = descriptor.with_composed_prompts(
            tidepool_runtime::session::ComposedPromptSnapshot::capture(
                "persisted generation".into(),
            ),
        );
        recovered
            .prepare_prompt_reload(actor, &[], &observation)
            .unwrap();
        assert_eq!(
            recovered
                .compose_prompts(actor, &[], &observation)
                .unwrap()
                .unwrap()
                .instructions(),
            "persisted generation"
        );
        assert_eq!(preparations.load(Ordering::SeqCst), 2);
        assert_eq!(composed.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn canonical_path_admission_preserves_authored_labels() {
        let first_path = tidepool_repr::ActorPath::parse("spawn-first").unwrap();
        let second_path = tidepool_repr::ActorPath::parse("spawn-second").unwrap();
        let first = descriptor().with_actor_path(first_path.clone());
        let second = descriptor().with_actor_path(second_path.clone());
        assert_eq!(first.display_label(), "an arbitrary human label");
        assert_eq!(second.display_label(), first.display_label());
        assert_eq!(first.actor_path(), Some(&first_path));
        assert_eq!(second.actor_path(), Some(&second_path));
        assert_ne!(first.actor_path(), second.actor_path());
    }

    #[test]
    fn unlabeled_actor_displays_its_canonical_path() {
        let path = tidepool_repr::ActorPath::parse("spawn-unlabeled").unwrap();
        let unlabeled = ActorDescriptor::new_optional(None, descriptor().placement())
            .with_actor_path(path.clone());
        assert_eq!(unlabeled.display_label(), "spawn-unlabeled");
        assert_eq!(unlabeled.actor_path(), Some(&path));
    }

    #[test]
    fn absent_and_explicit_empty_labels_remain_distinct_after_path_reassignment() {
        let first_path = tidepool_repr::ActorPath::parse("spawn-first").unwrap();
        let second_path = tidepool_repr::ActorPath::parse("spawn-second").unwrap();
        let absent = ActorDescriptor::new_optional(None, descriptor().placement())
            .with_actor_path(first_path.clone());
        let empty =
            ActorDescriptor::new("", descriptor().placement()).with_actor_path(first_path.clone());
        assert_eq!(absent.authored_label(), None);
        assert_eq!(absent.display_label(), "spawn-first");
        assert_eq!(empty.authored_label(), Some(""));
        assert_eq!(empty.display_label(), "");
        let absent = absent.with_actor_path(second_path.clone());
        let empty = empty.with_actor_path(second_path.clone());
        assert_eq!(absent.authored_label(), None);
        assert_eq!(absent.display_label(), "spawn-second");
        assert_eq!(empty.authored_label(), Some(""));
        assert_eq!(empty.display_label(), "");
        assert_eq!(absent.actor_path(), Some(&second_path));
        assert_eq!(empty.actor_path(), Some(&second_path));
    }

    #[test]
    fn root_identity_requires_canonical_path_and_independent_ancestry() {
        let unbound = descriptor();
        assert!(!unbound.is_root());
        let root = unbound
            .with_actor_path(tidepool_repr::ActorPath::parse("root").unwrap())
            .with_capabilities(ActorCapabilities::default().with_effect_keys(Vec::new()));
        assert!(
            root.is_root(),
            "effect availability does not identify the root"
        );
        let parent = ActorRef::first(crate::ActorId(1));
        assert!(!root.clone().with_creator(parent).is_root());
        assert!(!root.clone().with_supervisor_parent(parent).is_root());
        assert!(!root.with_context_parent(parent).is_root());
    }
}
