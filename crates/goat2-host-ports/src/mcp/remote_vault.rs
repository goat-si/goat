//! What an agent hears about Vault items on other machines: the tool's arguments, and how to go on without the value.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// secret.locate_peer_vault arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocatePeerVaultArgs {
    /// An https URL or origin. The path is ignored.
    pub origin: String,
}

const DELEGATE: &str = "The value stays on that machine. Start a child task there with task.create and target.host set to hostId, and give it only the step that needs the item. That machine's own Vault rules and approvals apply. Do not ask for the value, and do not ask the child to send it back.";

/// The answer of secret.locate_peer_vault: names and places, never a value.
pub fn located(origin: &str, reply: &goat2_contracts::RemoteVaultReply) -> Value {
    let items: Vec<Value> = reply
        .items
        .iter()
        .map(|item| {
            json!({
                "hostId": item.host_id,
                "hostName": item.host_name,
                "label": item.label,
                "canonicalOrigin": item.canonical_origin,
                "kind": item.kind,
            })
        })
        .collect();
    let guidance = if items.is_empty() {
        "No machine that answered has an item for this site. Use handoff.create to ask the person."
    } else {
        DELEGATE
    };
    json!({
        "origin": origin,
        "items": items,
        "notReached": reply.not_reached,
        "guidance": guidance,
    })
}

/// The result of handoff.create when the person chose to run the step where the item is.
pub fn run_there_result(request_id: &str, host_id: &str, host_name: &str) -> Value {
    json!({
        "status": "run_on_vault_host",
        "requestId": request_id,
        "hostId": host_id,
        "hostName": host_name,
        "note": DELEGATE,
        "next": { "path": "task.create", "args": { "target": { "host": host_id } } },
    })
}

#[cfg(test)]
mod tests {
    use goat2_contracts::RemoteVaultReply;

    use super::*;

    #[test]
    fn an_agent_gets_places_and_no_ids_of_items() {
        let reply: RemoteVaultReply = serde_json::from_value(json!({
            "items": [{
                "itemId": "sec_1", "label": "KEY", "canonicalOrigin": "https://a.example", "kind": "secret",
                "hostId": "node-a", "hostName": "Mac", "updatedAt": "2026-12-24T00:00:00Z",
            }],
            "notReached": ["Lab"],
        }))
        .unwrap();
        let value = located("https://a.example", &reply);
        assert_eq!(
            value["items"],
            json!([{
                "hostId": "node-a", "hostName": "Mac", "label": "KEY",
                "canonicalOrigin": "https://a.example", "kind": "secret",
            }])
        );
        assert_eq!(value["notReached"], json!(["Lab"]));
        assert!(value["guidance"].as_str().unwrap().contains("task.create"));
    }

    #[test]
    fn the_result_of_running_there_names_the_machine_for_the_child_task() {
        let value = run_there_result("sec_1", "node-a", "Mac");
        assert_eq!(value["next"]["args"]["target"]["host"], "node-a");
        assert_eq!(value["status"], "run_on_vault_host");
    }
}
