//! Reflect projection over one embedded actor's exact Store binding.

use std::sync::Arc;

use exomonad_actor::{
    ActorRef, ConversationReader, ConversationRole as Role, ConversationTurn,
    ConversationTurnState, ConversationUnavailable, TurnItem,
};
use harness::{
    embedding::HostIdentity,
    item::Item,
    model::RequestId,
    store::{EmbeddedConversationHistory, EmbeddedModelResponseState, Store},
};

pub(super) fn run_conversation_reader(
    store: Arc<Store>,
    recovery: Arc<exomonad_actor::ActorRecoveryJournal>,
) -> ConversationReader {
    Arc::new(move |actor, count| {
        let store = store.clone();
        let recovery = recovery.clone();
        Box::pin(async move {
            if count == 0 {
                return Ok(Vec::new());
            }
            let conversation = recovery
                .active_application_conversation(actor)
                .await
                .map_err(unreadable)?
                .ok_or(ConversationUnavailable::Unbound)?;
            let identity = super::embedded_recovery::identity_from_conversation(&conversation)
                .map_err(unreadable)?;
            read_conversation(&store, &identity, count)
        })
    })
}

pub(super) fn conversation_reader(
    store: Arc<Store>,
    identity_for: Arc<dyn Fn(ActorRef) -> Option<HostIdentity> + Send + Sync>,
) -> ConversationReader {
    Arc::new(move |actor, count| {
        let store = store.clone();
        let identity_for = identity_for.clone();
        Box::pin(async move {
            if count == 0 {
                return Ok(Vec::new());
            }
            let Some(identity) = identity_for(actor) else {
                return Err(ConversationUnavailable::Unbound);
            };
            read_conversation(&store, &identity, count)
        })
    })
}

fn read_conversation(
    store: &Store,
    identity: &HostIdentity,
    count: usize,
) -> Result<Vec<ConversationTurn>, ConversationUnavailable> {
    let history = store
        .embedded_conversation_history(identity)
        .map_err(unreadable)?;
    let mut turns = recent_turns(history, count);
    for turn in &mut turns {
        let request = RequestId(turn.turn.clone());
        for event in store.events(Some(&request)).map_err(unreadable)? {
            if event.kind != "responses_transport" {
                continue;
            }
            let observation: harness::transport::TransportObservation =
                serde_json::from_str(&event.payload).map_err(unreadable)?;
            let usage = observation.usage.as_ref();
            let count =
                |value: Option<u64>| value.map(i64::try_from).transpose().map_err(unreadable);
            turn.observations.push(exomonad_model::TurnObservation {
                event_id: event.id,
                provider: observation
                    .backend
                    .map(|backend| serde_json::to_value(backend))
                    .transpose()
                    .map_err(unreadable)?
                    .and_then(|backend| backend.as_str().map(str::to_owned)),
                model: observation.requested_model,
                input_tokens: count(usage.and_then(|usage| usage.input_tokens))?,
                cached_tokens: count(usage.and_then(|usage| usage.cached_tokens))?,
                output_tokens: count(usage.and_then(|usage| usage.output_tokens))?,
                reasoning_tokens: count(usage.and_then(|usage| usage.reasoning_tokens))?,
                duration_ms: count(observation.total_ms)?,
            });
        }
    }
    Ok(turns)
}

fn unreadable(error: impl std::fmt::Display) -> ConversationUnavailable {
    ConversationUnavailable::Unreadable(error.to_string())
}

fn recent_turns(history: EmbeddedConversationHistory, limit: usize) -> Vec<ConversationTurn> {
    if limit == 0 {
        return Vec::new();
    }
    let EmbeddedConversationHistory {
        head,
        history,
        mut responses,
    } = history;
    // Context edits can interleave notes with several segments of one
    // original request. Bound the number of distinct turns before rendering.
    let mut seen = std::collections::HashSet::new();
    let mut order: Vec<_> = history
        .iter()
        .map(|(request, _, _)| request)
        .filter(|request| seen.insert(*request))
        .collect();
    // Include a real empty inference, but never invent one for a snapshot
    // whose items all belong to earlier requests.
    if let Some(head) = head.as_ref().filter(|head| {
        !seen.contains(*head)
            && !matches!(
                responses.get(*head),
                Some(EmbeddedModelResponseState::Unknown)
            )
    }) {
        order.push(head);
    }
    let selected = &order[order.len().saturating_sub(limit)..];
    let positions: std::collections::HashMap<_, _> = selected
        .iter()
        .enumerate()
        .map(|(index, request)| (*request, index))
        .collect();
    let add_turn = |request: RequestId| ConversationTurn {
        state: match responses
            .remove(&request)
            .expect("snapshot observed every history request")
        {
            EmbeddedModelResponseState::InProgress => ConversationTurnState::InProgress,
            EmbeddedModelResponseState::Completed { response_id } => {
                ConversationTurnState::Completed {
                    provider_response_id: response_id,
                }
            }
            EmbeddedModelResponseState::Interrupted => ConversationTurnState::Interrupted,
            EmbeddedModelResponseState::Unknown => ConversationTurnState::Unknown,
        },
        turn: request.0,
        observations: Vec::new(),
        started_at: None,
        completed_at: None,
        items: Vec::new(),
    };
    let mut turns: Vec<_> = selected.iter().copied().cloned().map(add_turn).collect();
    for (request, _, item) in &history {
        let Some(&position) = positions.get(request) else {
            continue;
        };
        if let Some(item) = project_item(item) {
            turns[position].items.push(item);
        }
    }
    turns
}

/// Select just this response and the settled outputs of its own calls.
/// Context edits can move the history head and other jobs can finish while
/// synchronous calls run. Neither changes the owner of these operations.
pub(super) async fn completed_turn(
    store: &Arc<Store>,
    turn: harness::hooks::CompletedTurn<'_>,
) -> Result<exomonad_actor::CompletedTurn, String> {
    let disposition = match turn.disposition {
        harness::hooks::TurnDisposition::Continue => exomonad_actor::TurnDisposition::Continuing,
        harness::hooks::TurnDisposition::Finish => exomonad_actor::TurnDisposition::Finishing,
    };
    let mut items: Vec<_> = turn.items.iter().filter_map(project_item).collect();
    let operations: Vec<_> = items
        .iter()
        .filter_map(|item| match item {
            TurnItem::ToolCall { call, .. } => Some(harness::model::OperationId {
                origin: turn.origin.clone(),
                request: turn.request.clone(),
                call: harness::model::CallId(call.clone()),
            }),
            _ => None,
        })
        .collect();
    if !operations.is_empty() {
        let store = Arc::clone(store);
        items = tidepool_runtime::spawn_blocking_in_span(move || {
            for operation in operations {
                if let Some(output) = store
                    .replay_output_operation(&operation)
                    .map_err(|err| err.to_string())?
                {
                    items.push(project_item(&output).ok_or("unrecognized retained tool output")?);
                }
            }
            Ok::<_, String>(items)
        })
        .await
        .map_err(|err| err.to_string())??;
    }
    Ok(exomonad_actor::CompletedTurn {
        request: turn.request.0.clone(),
        disposition,
        items,
    })
}

fn project_item(item: &Item) -> Option<TurnItem> {
    let value = &item.0;
    match value.get("type")?.as_str()? {
        "message" => Some(TurnItem::Message {
            role: match value.get("role")?.as_str()? {
                "system" => Role::System,
                "developer" => Role::Developer,
                "user" => Role::User,
                "assistant" => Role::Assistant,
                _ => return None,
            },
            text: message_text(value.get("content")?),
        }),
        "function_call" | "custom_tool_call" => Some(TurnItem::ToolCall {
            call: value.get("call_id")?.as_str()?.to_owned(),
            tool: value.get("name")?.as_str()?.to_owned(),
            arguments: rendered(value.get("arguments").or_else(|| value.get("input"))?),
        }),
        "function_call_output" | "custom_tool_call_output" => Some(TurnItem::ToolResult {
            call: value.get("call_id")?.as_str()?.to_owned(),
            output: rendered(value.get("output").or_else(|| value.get("content"))?),
        }),
        _ => None,
    }
}

fn message_text(content: &serde_json::Value) -> String {
    match content {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn rendered(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::recent_turns;
    use harness::{
        item::ItemHash,
        model::RequestId,
        store::{EmbeddedConversationHistory, EmbeddedModelResponseState},
    };

    fn snapshot(
        history: Vec<(RequestId, ItemHash, harness::item::Item)>,
    ) -> EmbeddedConversationHistory {
        EmbeddedConversationHistory {
            head: history.last().map(|(request, _, _)| request.clone()),
            responses: history
                .iter()
                .map(|(request, _, _)| (request.clone(), EmbeddedModelResponseState::Unknown))
                .collect(),
            history,
        }
    }
    use serde_json::json;

    fn item(value: serde_json::Value) -> (RequestId, ItemHash, harness::item::Item) {
        (
            RequestId("request".into()),
            ItemHash("hash".into()),
            harness::item::Item(value),
        )
    }

    #[test]
    fn rewritten_history_counts_original_turns_once_and_skips_the_empty_snapshot() {
        let mut note = item(json!({"type":"message","role":"assistant","content":"kept"}));
        note.0 = RequestId("snapshot".into());
        let mut edited = snapshot(vec![
            item(json!({"type":"function_call","call_id":"a","name":"browse","arguments":"{}"})),
            note,
            item(json!({"type":"function_call_output","call_id":"a","output":"trimmed"})),
        ]);
        let head = RequestId("new-snapshot".into());
        edited.head = Some(head.clone());
        edited
            .responses
            .insert(head, EmbeddedModelResponseState::Unknown);
        let turns = recent_turns(edited.clone(), 2);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].turn, "request");
        assert_eq!(turns[0].items.len(), 2);
        assert_eq!(turns[1].turn, "snapshot");
        assert_eq!(recent_turns(edited, 1)[0].turn, "snapshot");
    }

    #[test]
    fn projects_recent_effective_history_in_recorded_order_and_bounds_turns() {
        let history = vec![
            (
                RequestId("older".into()),
                ItemHash("h1".into()),
                harness::item::Item(json!({
                    "type":"message", "role":"user", "content":[{"type":"input_text","text":"old"}]
                })),
            ),
            (
                RequestId("latest".into()),
                ItemHash("h2".into()),
                harness::item::Item(json!({
                    "type":"function_call", "call_id":"call-1", "name":"lookup", "arguments":{"q":"now"}
                })),
            ),
            (
                RequestId("latest".into()),
                ItemHash("h3".into()),
                harness::item::Item(json!({
                    "type":"function_call_output", "call_id":"call-1", "output":"found"
                })),
            ),
        ];

        let latest = recent_turns(snapshot(history.clone()), 1);
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].turn, "latest");
        assert_eq!(latest[0].started_at, None);
        assert_eq!(latest[0].completed_at, None);
        assert_eq!(latest[0].items.len(), 2);
        assert!(matches!(
            &latest[0].items[0],
            exomonad_actor::TurnItem::ToolCall { call, tool, arguments }
                if call == "call-1" && tool == "lookup" && arguments == r#"{"q":"now"}"#
        ));
        assert!(matches!(
            &latest[0].items[1],
            exomonad_actor::TurnItem::ToolResult { call, output }
                if call == "call-1" && output == "found"
        ));

        assert_eq!(recent_turns(snapshot(history), 10).len(), 2);
        assert!(
            recent_turns(snapshot(vec![item(json!({"type":"reasoning"}))]), 10)[0]
                .items
                .is_empty()
        );
    }
}

/// Canonical result inspection uses the same exact bound conversation as Reflect.
pub(super) fn result_reader(
    store: Arc<Store>,
    recovery: Arc<exomonad_actor::ActorRecoveryJournal>,
) -> exomonad_actor::ResultInspectionReader {
    Arc::new(move |actor, reference| {
        let store = store.clone();
        let recovery = recovery.clone();
        Box::pin(async move {
            use tidepool_bridge_effects::RfResultError;
            let conversation = recovery
                .active_application_conversation(actor)
                .await
                .map_err(|error| RfResultError::ResultUnreadable(error.to_string()))?
                .ok_or(RfResultError::ResultUnbound)?;
            let identity = super::embedded_recovery::identity_from_conversation(&conversation)
                .map_err(RfResultError::ResultUnreadable)?;
            let operation = harness::model::OperationId {
                origin: harness::model::ConversationIdentity::Embedded {
                    run: reference.run,
                    actor: harness::model::AgentPath(reference.actor),
                    incarnation: reference.incarnation,
                },
                request: harness::model::RequestId(reference.request),
                call: harness::model::CallId(reference.call),
            };
            let output = store
                .inspect_embedded_result(&identity, &operation)
                .map_err(|error| match error {
                    harness::store::StoreError::OperationOriginMismatch => {
                        RfResultError::ResultUnauthorized
                    }
                    error => RfResultError::ResultUnreadable(error.to_string()),
                })?
                .ok_or(RfResultError::ResultMissing)?;
            let text = output.item.0["output"].as_str().ok_or_else(|| {
                RfResultError::ResultUnreadable("canonical output has no text body".into())
            })?;
            serde_json::from_str(text)
                .map_err(|error| RfResultError::ResultUnreadable(error.to_string()))
        })
    })
}
