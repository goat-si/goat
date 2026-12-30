use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::text::clamp_bytes;
use goat2_contracts::{
    ContextHandoffId, CoveredRunOrdinals, HandoffStatus, ItemCompleted, ItemId, PendingHandoff,
    RunId, ThreadCard, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host_secrets::approval_values::ApprovalValues;

use super::{HANDOFF_SUMMARY_MAX_BYTES, PreparedHandoff, redact_handoff_text};

/// Safety margin below `BLOB_THRESHOLD_BYTES` for the serialized `ItemCompleted` JSON envelope.
pub(super) const MAX_HANDOFF_ITEM_JSON_BYTES: usize = BLOB_THRESHOLD_BYTES - 1_024;
const TRUNCATED_SUFFIX: &str = "\n[handoff summary truncated]";

/// Deterministic item id for this run's handoff turn item (v1 `ContextHandoffTurnItem.ts:29-32`).
pub fn handoff_item_id(run_id: &RunId, handoff_id: &ContextHandoffId) -> ItemId {
    ItemId::new(format!(
        "handoff:{}:{}",
        run_id.as_str(),
        handoff_id.as_str()
    ))
}

struct HandoffTurnItemState {
    status: TurnItemStatus,
    handoff_status: HandoffStatus,
    covered_run_ordinals: Option<CoveredRunOrdinals>,
    summary: Option<String>,
    completed_at: Option<String>,
}

fn build_handoff_turn_item(
    thread_id: &ThreadId,
    run_id: &RunId,
    card: &ThreadCard,
    pending: &PendingHandoff,
    state: HandoffTurnItemState,
    now: &str,
) -> TurnItem {
    TurnItem {
        id: handoff_item_id(run_id, &pending.context_handoff_id),
        thread_id: thread_id.clone(),
        run_id: Some(run_id.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: state.status,
        title: Some("Provider handoff".to_owned()),
        started_at: Some(now.to_owned()),
        completed_at: state.completed_at,
        updated_at: now.to_owned(),
        body: TurnItemBody::Handoff {
            context_handoff_id: pending.context_handoff_id.clone(),
            from_provider_instance_ids: vec![pending.from_provider_instance_id.clone()],
            to_provider_instance_id: pending.to_provider_instance_id.clone(),
            from_model_selections: Some(vec![pending.from_model_selection.clone()]),
            to_model: Some(card.engine.model_selection.model.clone()),
            strategy: pending.strategy.clone(),
            covered_run_ordinals: state.covered_run_ordinals,
            summary: state.summary,
            handoff_status: state.handoff_status,
        },
    }
}

/// Live `handoff` item published via `Host::item_started` while context delivery is in flight
/// (`TurnItemBody::Handoff` contract: `handoffStatus: "pending"`, `status: "running"`).
pub fn pending_handoff_item(
    thread_id: &ThreadId,
    run_id: &RunId,
    card: &ThreadCard,
    pending: &PendingHandoff,
    now: &str,
) -> TurnItem {
    build_handoff_turn_item(
        thread_id,
        run_id,
        card,
        pending,
        HandoffTurnItemState {
            status: TurnItemStatus::Running,
            handoff_status: HandoffStatus::Pending,
            covered_run_ordinals: None,
            summary: None,
            completed_at: None,
        },
        now,
    )
}

/// Durable `item.completed` for a provider handoff (`ready` or `failed`), clamped so its
/// serialized JSON always fits below `BLOB_THRESHOLD_BYTES`.
pub fn completed_handoff_item(
    thread_id: &ThreadId,
    run_id: &RunId,
    card: &ThreadCard,
    pending: &PendingHandoff,
    outcome: Result<&PreparedHandoff, &str>,
    values: &ApprovalValues,
    now: &str,
) -> ItemCompleted {
    let (item_status, handoff_status, covered_run_ordinals, raw_summary) = match outcome {
        Ok(prepared) => (
            TurnItemStatus::Completed,
            HandoffStatus::Ready,
            prepared.covered_run_ordinals,
            prepared.summary.clone(),
        ),
        Err(reason) => (
            TurnItemStatus::Failed,
            HandoffStatus::Failed,
            None,
            Some(redact_handoff_text(
                values,
                &format!("Context handoff failed: {reason}"),
            )),
        ),
    };
    let mut summary = raw_summary.map(|s| clamp_summary(&redact_handoff_text(values, &s)));
    let mut completed = ItemCompleted {
        run_id: run_id.clone(),
        item: build_handoff_turn_item(
            thread_id,
            run_id,
            card,
            pending,
            HandoffTurnItemState {
                status: item_status,
                handoff_status,
                covered_run_ordinals,
                summary: summary.clone(),
                completed_at: Some(now.to_owned()),
            },
            now,
        ),
        blob: None,
        full_item: None,
        engine_locator: None,
    };

    // Guard against pathological JSON escaping (e.g. quotes/control chars) pushing the un-blobbed
    // Handoff item above `BLOB_THRESHOLD_BYTES`.
    while let Ok(encoded) = serde_json::to_vec(&completed) {
        if encoded.len() <= MAX_HANDOFF_ITEM_JSON_BYTES {
            break;
        }
        let Some(current) = summary.take() else {
            break;
        };
        if current.len() <= TRUNCATED_SUFFIX.len() + 64 {
            // Drop summary entirely only if even a tiny stub cannot fit.
            set_handoff_summary(&mut completed.item.body, None);
            break;
        }
        let next_budget = current.len() / 2;
        let shrunk = clamp_with_suffix(&current, next_budget);
        set_handoff_summary(&mut completed.item.body, Some(shrunk.clone()));
        summary = Some(shrunk);
    }

    completed
}

fn set_handoff_summary(body: &mut TurnItemBody, next: Option<String>) {
    if let TurnItemBody::Handoff { summary, .. } = body {
        *summary = next;
    }
}

pub(super) fn clamp_summary(text: &str) -> String {
    clamp_with_suffix(text, HANDOFF_SUMMARY_MAX_BYTES)
}

fn clamp_with_suffix(text: &str, budget: usize) -> String {
    if text.len() <= budget {
        return text.to_owned();
    }
    if budget <= TRUNCATED_SUFFIX.len() {
        return clamp_bytes(TRUNCATED_SUFFIX.trim_start(), budget);
    }
    let mut out = clamp_bytes(text, budget - TRUNCATED_SUFFIX.len());
    out.push_str(TRUNCATED_SUFFIX);
    out
}
