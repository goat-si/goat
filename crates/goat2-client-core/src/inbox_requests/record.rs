//! One `DecisionItem` of a computer's Inbox list, reduced to what joining and answering need.

use serde_json::{Map, Value};

use super::actions::InboxRequestFacts;
use super::fleet::InboxReadiness;
use super::{InboxRequestKind, is_codex_hooks, is_owner_only_request};
use crate::feed_projection::requests::{
    parse_approval_options, project_inbox_object, resolve_inbox_approval_exact,
};
use crate::indexes::js_trim;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Record {
    pub item_id: String,
    /// The thread's id on the computer that asks. Empty when the item names none.
    pub thread_id: String,
    pub request_id: Option<String>,
    pub title: String,
    pub created_at: String,
    /// The computer that asks, when the item came through a hub: its node id as the hub wrote it.
    pub machine_node: Option<String>,
    pub machine_name: Option<String>,
    pub readiness: InboxReadiness,
    pub facts: InboxRequestFacts,
    pub routed_to_parent: bool,
}

fn trimmed(object: &Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn has_entries(object: Option<&Map<String, Value>>, key: &str) -> bool {
    object
        .and_then(|object| object.get(key))
        .and_then(Value::as_array)
        .is_some_and(|entries| !entries.is_empty())
}

/// An item without a request of its own is named by the item id. A durable decision's id holds its request id.
fn own_request_id(request_id: String, item_id: &str, thread_id: &str) -> String {
    if request_id != item_id || thread_id.is_empty() {
        return request_id;
    }
    ["pending:", "decision:"]
        .iter()
        .find_map(|prefix| {
            request_id
                .strip_prefix(prefix)?
                .strip_prefix(thread_id)?
                .strip_prefix(':')
                .filter(|rest| !rest.is_empty())
        })
        .map(str::to_owned)
        .unwrap_or(request_id)
}

/// None for an item that is no open Inbox request: a closed one, a usage limit, or one without an id.
pub(super) fn read(item: &Value) -> Option<Record> {
    let object = item.as_object()?;
    let item_id = trimmed(object, "id")?;
    if trimmed(object, "status").is_some_and(|status| status != "open") {
        return None;
    }
    let projected = project_inbox_object(object);
    let pending = object.get("pending").and_then(Value::as_object);
    let approval = pending
        .and_then(|pending| pending.get("approval"))
        .and_then(Value::as_object);
    let mut kind = InboxRequestKind::from_wire(projected.kind.as_wire())?;
    if projected.kind.as_wire() == "unknown" && trimmed(object, "kind").is_none() {
        // A host that predates `kind` still sends what it asks.
        if has_entries(pending, "questions") {
            kind = InboxRequestKind::Question;
        } else if approval.is_some() {
            kind = InboxRequestKind::Approval;
        }
    }
    let thread_id = projected
        .thread_id
        .as_deref()
        .map(js_trim)
        .unwrap_or_default()
        .to_owned();
    let request_id = projected
        .request_id
        .as_deref()
        .map(js_trim)
        .filter(|id| !id.is_empty())
        .map(|id| own_request_id(id.to_owned(), &item_id, &thread_id));
    let owner_only = request_id.as_deref().is_some_and(is_owner_only_request)
        || approval
            .and_then(|approval| trimmed(approval, "kind"))
            .is_some_and(|kind| is_codex_hooks(&kind));
    // A list never says which fields a secret request wants, so its thread is read first.
    let is_whole = projected.is_live_answerable
        && match kind {
            InboxRequestKind::Question => has_entries(pending, "questions"),
            InboxRequestKind::Secret => false,
            _ => true,
        };
    let readiness = if owner_only {
        InboxReadiness::OwnerOnly
    } else if kind == InboxRequestKind::Unsupported || thread_id.is_empty() {
        InboxReadiness::Unsupported
    } else if is_whole {
        InboxReadiness::Ready
    } else {
        InboxReadiness::NeedsLoading
    };
    let pending_item = pending
        .and_then(|pending| pending.get("item"))
        .and_then(Value::as_object);
    let dock_item = object
        .get("dock")
        .and_then(Value::as_object)
        .and_then(|dock| dock.get("item"))
        .and_then(Value::as_object);
    let machine = object.get("machine").and_then(Value::as_object);
    Some(Record {
        title: trimmed(object, "title").unwrap_or_default(),
        created_at: trimmed(object, "createdAt").unwrap_or_default(),
        machine_node: machine.and_then(|machine| trimmed(machine, "nodeId")),
        machine_name: machine.and_then(|machine| trimmed(machine, "name")),
        readiness,
        facts: InboxRequestFacts {
            kind,
            approval_decisions: parse_approval_options(
                approval.and_then(|approval| approval.get("options")),
            )
            .into_iter()
            .map(|option| option.decision)
            .collect(),
            has_options: has_entries(Some(object), "options"),
            secret_kind: None,
            exact: kind == InboxRequestKind::Approval
                && resolve_inbox_approval_exact(approval, pending_item, dock_item),
        },
        routed_to_parent: trimmed(object, "routedTo").as_deref() == Some("parent"),
        item_id,
        thread_id,
        request_id,
    })
}
