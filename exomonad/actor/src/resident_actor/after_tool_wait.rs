//! One presentation invocation retains its admitted handler and completed output.

use super::*;
use crate::WorkbenchToolCall;

pub(super) fn result_payload(
    call: &WorkbenchToolCall,
    handle: Option<&str>,
    ordinal: u64,
    output: &str,
    value: Option<serde_json::Value>,
) -> serde_json::Value {
    serde_json::json!({
        "call": { "name": call.name, "arguments": call.arguments },
        "result": {
            "name": call.name,
            "handle": handle,
            "ordinal": ordinal,
            "output": output,
            "value": value.unwrap_or(serde_json::Value::Null),
        },
    })
}

/// A locator exists only for a receipt owned by this hosted checkpoint. Nested
/// calls that merely carry their ancestor's operation do not own its output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ResultTarget {
    Hosted {
        operation: exomonad_tool::OriginalOperation,
        item_index: usize,
    },
    Unbound,
}

impl ResultTarget {
    pub(super) fn capture(
        invocation: Option<&crate::resident_tools::WorkbenchCallKey>,
        checkpoint: Option<&crate::ContextCheckpointBoundary>,
        item_index: usize,
    ) -> Self {
        let Some(invocation) = invocation.filter(|key| key.is_original_invocation()) else {
            return Self::Unbound;
        };
        match (
            invocation.invocation().model_operation(),
            checkpoint.and_then(|boundary| boundary.hosted()),
        ) {
            (Some(operation), Some(hosted))
                if operation == hosted
                    && operation.is_complete()
                    && operation.external_thread().is_none() =>
            {
                Self::Hosted {
                    operation: operation.clone(),
                    item_index,
                }
            }
            _ => Self::Unbound,
        }
    }

    fn handle(&self) -> Option<String> {
        match self {
            Self::Hosted {
                operation,
                item_index,
            } => Some(
                serde_json::json!({
                    "operation": operation, "item": item_index,
                })
                .to_string(),
            ),
            Self::Unbound => None,
        }
    }
}

pub(super) struct AfterToolFrame {
    handler: crate::resident_workbench::InstalledAfterTool,
    call: WorkbenchToolCall,
    output: String,
    value: Option<serde_json::Value>,
    ordinal: u64,
    target: ResultTarget,
    handle: Option<String>,
    entered: tokio::time::Instant,
    remaining_display_budget: usize,
}

/// The actor reserves this slot ordinal and selects its original handler
/// before capture. The frame is moved through successor tasks, never recaptured.
pub(super) fn capture(
    handler: crate::resident_workbench::InstalledAfterTool,
    call: WorkbenchToolCall,
    output: String,
    value: Option<serde_json::Value>,
    ordinal: u64,
    remaining: usize,
    target: ResultTarget,
) -> AfterToolFrame {
    let entered = tokio::time::Instant::now();
    AfterToolFrame {
        handler,
        call,
        output,
        value,
        ordinal,
        handle: target.handle(),
        target,
        entered,
        remaining_display_budget: remaining,
    }
}

impl AfterToolFrame {
    pub(super) fn actor(&self) -> crate::ActorRef {
        self.handler.actor()
    }

    pub(super) fn dispatch(&self) -> &Arc<RootCustody> {
        &self.handler.tools().dispatch
    }

    pub(super) fn call(&self) -> &WorkbenchToolCall {
        &self.call
    }

    pub(super) fn ordinal(&self) -> u64 {
        self.ordinal
    }

    pub(super) fn handle(&self) -> Option<&str> {
        self.handle.as_deref()
    }

    pub(super) fn accepts_handle(&self, offered: &str) -> bool {
        matches!(&self.target, ResultTarget::Hosted { .. }) && self.handle() == Some(offered)
    }

    pub(super) fn provenance(&self) -> String {
        self.handler.tools().provenance()
    }

    pub(super) fn revision(&self) -> &str {
        self.handler.tools().revision().unwrap_or("(run)")
    }

    pub(super) fn entered(&self) -> tokio::time::Instant {
        self.entered
    }

    pub(super) fn remaining_display_budget(&self) -> usize {
        self.remaining_display_budget
    }

    pub(super) fn payload(&self) -> serde_json::Value {
        result_payload(
            &self.call,
            self.handle(),
            self.ordinal,
            &self.output,
            self.value.clone(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operation() -> exomonad_tool::OriginalOperation {
        exomonad_tool::OriginalOperation {
            origin: exomonad_tool::ConversationOrigin::Embedded {
                run: "run".into(),
                actor: "/root".into(),
                incarnation: "3".into(),
            },
            request_id: "request".into(),
            call_id: "call".into(),
        }
    }

    #[test]
    fn result_target_requires_its_own_exact_hosted_checkpoint() {
        let operation = operation();
        let key = crate::resident_tools::WorkbenchCallKey::original(&operation);
        let boundary = crate::ContextCheckpointBoundary::Hosted(operation.clone());
        let first = ResultTarget::capture(Some(&key), Some(&boundary), 0);
        let second = ResultTarget::capture(Some(&key), Some(&boundary), 1);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&first.handle().unwrap()).unwrap(),
            serde_json::json!({"operation": operation, "item": 0})
        );
        assert_ne!(first.handle(), second.handle());
        assert_eq!(
            ResultTarget::capture(None, Some(&boundary), 0),
            ResultTarget::Unbound
        );
        assert_eq!(
            ResultTarget::capture(Some(&key), None, 0),
            ResultTarget::Unbound
        );
        let mut foreign = operation.clone();
        foreign.call_id = "foreign".into();
        assert_eq!(
            ResultTarget::capture(
                Some(&key),
                Some(&crate::ContextCheckpointBoundary::Hosted(foreign)),
                0
            ),
            ResultTarget::Unbound
        );
        let external = crate::ContextCheckpointBoundary::external(
            "thread".into(),
            "request".into(),
            "call".into(),
        );
        let external_key =
            crate::resident_tools::WorkbenchCallKey::original(external.hosted().unwrap());
        assert_eq!(
            ResultTarget::capture(Some(&external_key), Some(&external), 0),
            ResultTarget::Unbound
        );
        let mut nested = key.invocation().clone();
        nested.namespace = Some("nested".into());
        let nested = crate::resident_tools::WorkbenchCallKey::from(nested);
        assert_eq!(
            ResultTarget::capture(Some(&nested), Some(&boundary), 0),
            ResultTarget::Unbound
        );
    }

    #[test]
    fn after_tool_result_keeps_semantic_value_and_presentation_separate() {
        let call = WorkbenchToolCall {
            name: "inspect".into(),
            arguments: serde_json::json!({}),
        };
        let value = serde_json::json!({"ready": true, "count": 4});
        let payload = result_payload(
            &call,
            Some("toolResult8"),
            8,
            "four entries are ready",
            Some(value.clone()),
        );
        assert_eq!(payload["result"]["value"], value);
        assert_eq!(payload["result"]["output"], "four entries are ready");

        let notebook = result_payload(&call, None, 9, "notebook output", None);
        assert!(notebook["result"]["value"].is_null());
        assert!(notebook["result"]["handle"].is_null());
    }
}

/// Only the original workbench's native begin runs here. The actor applies the
/// returned step under its existing fence and owns effect settlement.
pub(super) async fn prepare<H, O>(
    frame: &AfterToolFrame,
    workbench: &crate::ResidentActorWorkbench<H, O>,
    context: ActorSessionContext,
) -> Result<ResidentWorkbenchStep, ResidentActorWorkbenchError>
where
    H: DispatchEffect<O> + Send + 'static,
    O: OutputSink + Sync + 'static,
{
    if frame.actor() != context.actor {
        Err(ResidentActorWorkbenchError::ActorProtocol(
            "after-tool lease belongs to another actor incarnation".into(),
        ))
    } else {
        let mut context = context;
        context.haskell_effects_alias = frame.handler.entry().execution_effects().clone();
        workbench
            .begin_after_tool(
                context,
                Arc::clone(frame.dispatch()),
                frame.call.name.clone(),
                frame.payload(),
            )
            .await
    }
}
