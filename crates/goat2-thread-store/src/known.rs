//! Reject future enum values on writes, while allowing them during replay.
use crate::contract::*;

macro_rules! require_known {
    ($value:expr, $field:literal) => {
        if !$value.is_known() {
            return Some($field);
        }
    };
}
fn attachments(items: &[ChatAttachment]) -> Option<&'static str> {
    for item in items {
        require_known!(item.kind, "attachments.type");
    }
    None
}
fn item(item: &TurnItem) -> Option<&'static str> {
    require_known!(item.status, "item.status");
    if let Some(native) = &item.native_item_ref {
        require_known!(native.strength, "item.nativeItemRef.strength");
    }
    match &item.body {
        TurnItemBody::Unknown(_) => return Some("item.type"),
        TurnItemBody::Handoff {
            strategy,
            handoff_status,
            ..
        } => {
            require_known!(strategy, "item.strategy");
            require_known!(handoff_status, "item.handoffStatus");
        }
        TurnItemBody::WorkspacePreparation {
            reason: Some(reason),
            ..
        } => require_known!(reason, "item.reason"),
        TurnItemBody::UserMessage {
            created_by,
            creation_source,
            input_intent,
            attachments: a,
            ..
        } => {
            require_known!(created_by, "item.createdBy");
            require_known!(creation_source, "item.creationSource");
            require_known!(input_intent, "item.inputIntent");
            if let Some(field) = attachments(a) {
                return Some(field);
            }
        }
        TurnItemBody::AssistantMessage {
            phase,
            delivery,
            attachments: a,
            ..
        } => {
            if let Some(v) = phase {
                require_known!(v, "item.phase");
            }
            if let Some(v) = delivery {
                require_known!(v, "item.delivery");
            }
            if let Some(a) = a
                && let Some(field) = attachments(a)
            {
                return Some(field);
            }
        }
        TurnItemBody::TodoList { steps, .. } => {
            for step in steps {
                require_known!(step.status, "item.steps.status");
            }
        }
        TurnItemBody::ApprovalRequest {
            request_kind,
            options,
            ..
        } => {
            require_known!(request_kind, "item.requestKind");
            if let Some(options) = options {
                for option in options {
                    require_known!(option.decision, "item.options.decision");
                }
            }
        }
        TurnItemBody::SystemNotice {
            severity: Some(v), ..
        } => require_known!(v, "item.severity"),
        TurnItemBody::Error { failure, .. } => require_known!(failure.class, "item.failure.class"),
        TurnItemBody::Subagent { origin, .. } => require_known!(origin, "item.origin"),
        TurnItemBody::DynamicTool {
            output_meta: Some(meta),
            ..
        } => {
            // The check serde makes on write (bound, no repeated keys), named before serializing.
            if !goat2_contracts::compact_tool_output_is_writable(meta) {
                return Some("item.outputMeta");
            }
            if let Some(status) = &meta.status {
                require_known!(status, "item.outputMeta.status");
            }
            for entry in meta.threads.iter().flatten() {
                if let Some(status) = &entry.status {
                    require_known!(status, "item.outputMeta.threads.status");
                }
            }
        }
        TurnItemBody::ScreenCell {
            cell_status,
            action,
            engine,
            engine_choice,
            images,
            ..
        } => {
            // The cell row is privacy-narrow: no free-form text (a window title or URL), bounded images.
            if item.title.is_some() {
                return Some("item.title");
            }
            if images.len() > goat2_contracts::SCREEN_CELL_MAX_IMAGES {
                return Some("item.images");
            }
            require_known!(cell_status, "item.cellStatus");
            require_known!(action, "item.action");
            if let Some(engine) = engine {
                require_known!(engine, "item.engine");
            }
            if let Some(choice) = engine_choice {
                require_known!(choice.engine, "item.engineChoice.engine");
                if choice.attempts.len() > goat2_contracts::SCREEN_ENGINE_MAX_ATTEMPTS {
                    return Some("item.engineChoice.attempts");
                }
                if !goat2_contracts::is_storable_engine_reason(&choice.reason) {
                    return Some("item.engineChoice.reason");
                }
                for attempt in &choice.attempts {
                    require_known!(attempt.engine, "item.engineChoice.attempts.engine");
                    if attempt
                        .reason
                        .as_deref()
                        .is_some_and(|r| !goat2_contracts::is_storable_engine_reason(r))
                    {
                        return Some("item.engineChoice.attempts.reason");
                    }
                }
            }
            for image in images {
                if !goat2_contracts::is_valid_screen_cell_attachment_id(&image.attachment_id) {
                    return Some("item.images.attachmentId");
                }
                require_known!(image.mime_type, "item.images.mimeType");
            }
        }
        _ => {}
    }
    None
}
fn request(r: &RequestOpened) -> Option<&'static str> {
    require_known!(r.kind, "kind");
    // A hand-off target or need newer than this build is read-only: never written (3h-1).
    if let Some(h) = &r.handoff {
        if matches!(h.target, HandoffTarget::Unknown(_)) {
            return Some("handoff.target.kind");
        }
        if let Some(need) = &h.need {
            require_known!(need, "handoff.need");
        }
    }
    if let Some(i) = &r.item {
        return item(i);
    }
    None
}
fn queued(q: &QueuedInput) -> Option<&'static str> {
    require_known!(q.mode, "mode");
    attachments(&q.attachments)
}
fn checkpoint(c: &Checkpoint) -> Option<&'static str> {
    if let Some(goal) = &c.card.goal {
        require_known!(goal.status, "card.goal.status");
    }
    require_known!(c.card.kind, "card.kind");
    require_known!(c.card.status, "card.status");
    require_known!(c.card.follow_up_mode, "card.followUpMode");
    if let Some(v) = &c.card.interaction_mode {
        require_known!(v, "card.interactionMode");
    }
    require_known!(c.card.engine.runtime_mode, "card.engine.runtimeMode");
    if let Some(v) = &c.card.engine.interaction_mode {
        require_known!(v, "card.engine.interactionMode");
    }
    if let Some(n) = &c.card.needs_you {
        require_known!(n.kind, "card.needsYou.kind");
    }
    for q in c
        .fold
        .queued_inputs
        .iter()
        .chain(&c.fold.steered_inputs)
        .chain(&c.fold.pending_steers)
        .chain(c.fold.held_inputs.iter().flat_map(|h| &h.inputs))
    {
        if let Some(field) = queued(q) {
            return Some(field);
        }
    }
    for r in &c.fold.open_requests {
        if let Some(field) = request(r) {
            return Some(field);
        }
    }
    if let Some(v) = &c.fold.last_run_outcome {
        require_known!(v, "fold.lastRunOutcome");
    }
    None
}
pub(crate) fn event(e: &LogEvent) -> Option<&'static str> {
    match e {
        LogEvent::GoalUpdated(e) => {
            if let Some(goal) = &e.goal {
                require_known!(goal.status, "goal.status");
            }
        }
        LogEvent::ThreadCreated(e) => {
            require_known!(e.kind, "kind");
            require_known!(e.follow_up_mode, "followUpMode");
            require_known!(e.engine.runtime_mode, "engine.runtimeMode");
            if let Some(v) = &e.engine.interaction_mode {
                require_known!(v, "engine.interactionMode");
            }
        }
        LogEvent::ThreadChanged(e) => {
            if let Some(v) = &e.interaction_mode {
                require_known!(v, "interactionMode");
            }
            if let Some(v) = &e.runtime_mode {
                require_known!(v, "runtimeMode");
            }
            if let Some(v) = &e.follow_up_mode {
                require_known!(v, "followUpMode");
            }
            if let Some(v) = &e.kind {
                require_known!(v, "kind");
            }
        }
        LogEvent::InputAccepted(e) => {
            require_known!(e.mode, "mode");
            if let Some(kind) = &e.kind {
                require_known!(kind, "kind");
            }
            if e.kind == Some(InputKind::MergeBack) {
                if e.source.is_none() {
                    return Some("source");
                }
                if e.request_hash.is_none() {
                    return Some("requestHash");
                }
            } else if e.source.is_some() || e.request_hash.is_some() {
                return Some("kind");
            }
            return attachments(&e.attachments);
        }
        LogEvent::InputChanged(e) => {
            if let Some(v) = &e.mode {
                require_known!(v, "mode");
            }
        }
        LogEvent::InputDelivered(e) => {
            require_known!(e.delivered_as, "as");
            require_known!(e.outcome, "outcome");
        }
        LogEvent::ItemCompleted(e) => return item(&e.item),
        LogEvent::RequestOpened(e) => return request(e),
        LogEvent::RequestResolved(e) => require_known!(e.outcome, "outcome"),
        LogEvent::RunFinished(e) => {
            require_known!(e.outcome, "outcome");
            if let Some(v) = &e.stopped_by {
                require_known!(v, "stoppedBy");
            }
        }
        LogEvent::ChildReported(e) => require_known!(e.status, "status"),
        LogEvent::UserNotified(e) => {
            require_known!(e.kind, "kind");
            if let Some(v) = &e.source {
                require_known!(v, "source");
            }
        }
        LogEvent::Checkpoint(e) => return checkpoint(e),
        LogEvent::ProviderSwitched(e) => require_known!(e.strategy, "strategy"),
        _ => {}
    }
    None
}

#[cfg(test)]
mod interaction_mode_tests {
    use super::*;

    #[test]
    fn checkpoint_rejects_unknown_interaction_mode() {
        let mut file: CardFile = serde_json::from_str(include_str!(
            "../../goat2-contracts/tests/fixtures/card_file/example.json"
        ))
        .unwrap();
        file.card.engine.interaction_mode = Some(ProviderInteractionMode::Unknown("future".into()));
        let checkpoint = LogEvent::Checkpoint(Box::new(Checkpoint {
            card: file.card,
            fold: file.fold,
        }));
        assert_eq!(event(&checkpoint), Some("card.engine.interactionMode"));
    }
}
