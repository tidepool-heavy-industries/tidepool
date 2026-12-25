//! Actor-owned notebook requests and authenticated checkpoint coordinates.

use tidepool_runtime::session::WorkbenchExecutionId;

/// Exact invocation identity used to settle captured context checkpoints.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContextCheckpointBoundary {
    Hosted(exomonad_tool::OriginalOperation),
    Route {
        actor_id: u64,
        incarnation: u64,
        watch_id: u64,
    },
    Execution {
        actor_id: u64,
        incarnation: u64,
        execution_id: WorkbenchExecutionId,
    },
}

impl ContextCheckpointBoundary {
    #[must_use]
    pub fn external(thread_id: String, request_id: String, call_id: String) -> Self {
        Self::Hosted(exomonad_tool::OriginalOperation {
            origin: exomonad_tool::ConversationOrigin::External { thread_id },
            request_id,
            call_id,
        })
    }

    #[must_use]
    pub fn hosted(&self) -> Option<&exomonad_tool::OriginalOperation> {
        match self {
            Self::Hosted(operation) => Some(operation),
            Self::Route { .. } | Self::Execution { .. } => None,
        }
    }

    #[must_use]
    pub fn is_complete(&self) -> bool {
        match self {
            Self::Hosted(operation) => operation.is_complete(),
            Self::Route { .. } | Self::Execution { .. } => true,
        }
    }
}

/// One ordered request against a persistent Haskell workbench.
///
/// MCP, provider-native fenced execution, tests, and other frontends share
/// item sequencing and input mounting through this transport-neutral value.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkbenchRequest {
    operation: WorkbenchOperation,
    /// Frontends can pass the notebook binding through endpoint selection.
    /// It is mounted only if the selected endpoint runs authored source.
    pub input: Option<serde_json::Value>,
    /// Request the frontend's expanded diagnostic receipt when supported.
    pub verbose: Option<bool>,
    /// Runtime-minted identity for one exact hosted tool call.
    ///
    /// This is not accepted from JSON. The transport owner derives it from
    /// authenticated call coordinates before actor dispatch, allowing the
    /// actor to return a committed receipt when that exact call is retried.
    execution_id: Option<WorkbenchExecutionId>,
    /// Trusted transport coordinates; never accepted from authored JSON.
    checkpoint_boundary: Option<ContextCheckpointBoundary>,
}

/// Preparation changes the cursor. The original operation remains the replay key.
#[derive(Debug, Clone, PartialEq)]
enum WorkbenchOperation {
    Cell(String),
    Tool(WorkbenchToolCall),
    InitialContext(serde_json::Value),
    // Only the request ID belongs to the journal. The actor owns the turn.
    AfterTurn(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct WorkbenchToolCall {
    pub name: String,
    pub arguments: serde_json::Value,
}

impl WorkbenchRequest {
    fn new(operation: WorkbenchOperation) -> Self {
        Self {
            operation,
            input: None,
            verbose: None,
            execution_id: None,
            checkpoint_boundary: None,
        }
    }

    pub(crate) fn for_initial_context(input: serde_json::Value) -> Self {
        Self::new(WorkbenchOperation::InitialContext(input))
    }

    pub(crate) fn for_after_turn(request: String) -> Self {
        Self::new(WorkbenchOperation::AfterTurn(request))
    }

    pub fn for_tool(name: String, arguments: serde_json::Value) -> Self {
        Self::new(WorkbenchOperation::Tool(WorkbenchToolCall {
            name,
            arguments,
        }))
    }

    pub fn tool_call(&self) -> Option<&WorkbenchToolCall> {
        match &self.operation {
            WorkbenchOperation::Tool(call) => Some(call),
            _ => None,
        }
    }

    #[must_use]
    pub fn from_cell_input(source: &str) -> Self {
        Self::new(WorkbenchOperation::Cell(source.to_owned()))
    }

    #[must_use]
    pub fn cell_source(&self) -> Option<&str> {
        match &self.operation {
            WorkbenchOperation::Cell(source) => Some(source),
            _ => None,
        }
    }

    /// Only authored source can reference the notebook's JSON binding.
    /// Installed dispatchers receive their arguments through their own entry.
    pub(crate) fn normalized_cell_input(&self) -> Option<serde_json::Value> {
        self.cell_source()?;
        self.input
            .as_ref()
            .map(tidepool_runtime::session::normalize_workbench_input)
    }

    pub(crate) fn initial_context_input(&self) -> Option<&serde_json::Value> {
        match &self.operation {
            WorkbenchOperation::InitialContext(input) => Some(input),
            _ => None,
        }
    }

    pub(crate) fn operation_label(&self) -> Option<&str> {
        match &self.operation {
            WorkbenchOperation::Cell(_) => None,
            WorkbenchOperation::Tool(call) => Some(&call.name),
            WorkbenchOperation::InitialContext(_) => {
                Some(super::LifecycleSlot::InitialContext.name())
            }
            WorkbenchOperation::AfterTurn(_) => Some(super::LifecycleSlot::AfterTurn.name()),
        }
    }

    #[must_use]
    pub fn with_execution_id(mut self, execution_id: WorkbenchExecutionId) -> Self {
        self.execution_id = Some(execution_id);
        self
    }

    #[must_use]
    pub fn execution_id(&self) -> Option<&WorkbenchExecutionId> {
        self.execution_id.as_ref()
    }

    #[must_use]
    pub fn with_checkpoint_boundary(mut self, boundary: ContextCheckpointBoundary) -> Self {
        self.checkpoint_boundary = Some(boundary);
        self
    }

    #[must_use]
    pub fn checkpoint_boundary(&self) -> Option<&ContextCheckpointBoundary> {
        self.checkpoint_boundary.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_source_and_tool_arguments_have_distinct_replay_identity() {
        let cell = WorkbenchRequest::from_cell_input("pure ()");
        assert_eq!(cell.operation_label(), None);
        assert_eq!(cell.cell_source(), Some("pure ()"));
        assert!(cell.tool_call().is_none());
        assert!(cell.execution_id().is_none());
        assert!(cell.checkpoint_boundary().is_none());
        assert_ne!(cell, WorkbenchRequest::from_cell_input("pure 1"));
        assert_ne!(
            cell,
            WorkbenchRequest::for_tool("pure ()".into(), serde_json::Value::Null)
        );
    }

    #[test]
    fn lifecycle_replay_data_never_requests_a_notebook_input() {
        let encoded = serde_json::json!(r#"{"key":"one"}"#);
        let context = WorkbenchRequest::for_initial_context(encoded.clone());
        let hook = WorkbenchRequest::for_after_turn(encoded.as_str().unwrap().to_owned());
        assert_eq!(context.normalized_cell_input(), None);
        assert_eq!(hook.normalized_cell_input(), None);
        assert_eq!(context.initial_context_input(), Some(&encoded));
        assert_eq!(hook.initial_context_input(), None);
        assert_ne!(hook, context);
        assert_ne!(hook, WorkbenchRequest::for_after_turn("other".into()));
        assert_ne!(
            context,
            WorkbenchRequest::for_initial_context(serde_json::Value::Null)
        );
        let mut cell = WorkbenchRequest::from_cell_input("display input");
        assert_eq!(cell.normalized_cell_input(), None);
        let mut unbound = WorkbenchRequest::for_tool("haskell".into(), "display input".into());
        unbound.input = Some(encoded);
        assert_eq!(unbound.normalized_cell_input(), None);
        cell = crate::kernel::WorkbenchInvocationMetadata::capture(&unbound).apply(cell);
        assert_eq!(
            cell.normalized_cell_input(),
            Some(serde_json::json!({"key":"one"}))
        );
        cell.input = Some(serde_json::Value::Null);
        assert_eq!(cell.normalized_cell_input(), Some(serde_json::Value::Null));
    }

    #[test]
    fn named_tool_arguments_are_data_and_part_of_replay_identity() {
        let script = "cat <<'EOF'\n\":} [bash| λ |]\"\nEOF\n";
        let request = WorkbenchRequest::for_tool("bash".into(), script.into());
        assert_eq!(request.operation_label(), Some("bash"));
        let retained = WorkbenchRequest::for_after_turn(script.into());
        let same_label = WorkbenchRequest::for_tool("afterTurn".into(), script.into());
        assert_eq!(retained.operation_label(), same_label.operation_label());
        assert!(retained.tool_call().is_none());
        assert!(retained.cell_source().is_none());
        assert_ne!(retained, same_label);
        assert_eq!(request.tool_call().unwrap().arguments, script);
        assert_eq!(request, request.clone());
        assert_ne!(
            request,
            WorkbenchRequest::for_tool("bash".into(), "other".into())
        );
        assert_ne!(
            request,
            WorkbenchRequest::for_tool("other".into(), script.into())
        );
    }
}
