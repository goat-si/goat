//! Where a Vault item for a site is saved when it is on another machine.
//!
//! Only metadata is in these types. A Vault never leaves its machine: a person can run the step there, or have one value
//! sealed for one request ([crate::SealedSecretEnvelope]).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::MachineRef;

/// Most items one machine names for one site.
pub const MAX_REMOTE_VAULT_ITEMS: usize = 16;

crate::open_enum! {
    /// What a Vault item holds.
    pub enum RemoteVaultItemKind {
        /// One value, without a user name.
        Secret => "secret",
    }
}

/// A Vault item on another machine. Closed: a machine that sends any other field is refused, so a value, a user name or
/// the free-text description cannot travel with it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemoteVaultItem {
    pub item_id: String,
    /// The name the person gave the item.
    pub label: String,
    pub canonical_origin: String,
    pub kind: RemoteVaultItemKind,
    /// Device id of the machine that holds it. The machine that asked fills this in from the connection.
    pub host_id: String,
    pub host_name: String,
    pub updated_at: String,
    /// The person allowed this item to be sent without a tap when both machines are protected. Off unless set.
    #[serde(default)]
    pub allow_cross_machine_auto_transfer: bool,
}

/// Without the label, which is personal.
impl std::fmt::Debug for RemoteVaultItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteVaultItem")
            .field("item_id", &self.item_id)
            .field("host_id", &self.host_id)
            .finish_non_exhaustive()
    }
}

/// Result of a remote_vault command with the action locate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RemoteVaultReply {
    pub items: Vec<RemoteVaultItem>,
    /// Names of machines that did not answer. They may hold an item too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<String>>", optional)]
    pub not_reached: Vec<String>,
}

/// What a person does with a pending secret request whose item is on another machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemoteVaultAction {
    /// Ask the linked machines which of them have an item for the site of the request.
    Locate {},
    /// Close the request and tell the agent to run this step on the machine that has the item.
    RunThere {
        vault_host: MachineRef,
        item_id: String,
    },
    /// Send the item once, sealed for this request. Only a person connected to the machine that has the item can
    /// approve it.
    TransferOnce {
        vault_host: MachineRef,
        item_id: String,
        /// The site the person saw on the card.
        canonical_origin: String,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn item() -> Value {
        json!({
            "itemId": "sec_1", "label": "DEPLOY_KEY", "canonicalOrigin": "https://deploy.example", "kind": "secret",
            "hostId": "node-a", "hostName": "Mac Studio", "updatedAt": "2026-12-24T00:00:00Z",
            "allowCrossMachineAutoTransfer": false,
        })
    }

    #[test]
    fn an_item_has_exactly_the_agreed_fields() {
        let read: RemoteVaultItem = serde_json::from_value(item()).unwrap();
        let written = serde_json::to_value(read).unwrap();
        assert_eq!(written, item());
        let mut fields: Vec<_> = written.as_object().unwrap().keys().cloned().collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "allowCrossMachineAutoTransfer",
                "canonicalOrigin",
                "hostId",
                "hostName",
                "itemId",
                "kind",
                "label",
                "updatedAt"
            ]
        );
    }

    #[test]
    fn any_other_field_is_refused() {
        for field in [
            "value",
            "secret",
            "password",
            "username",
            "description",
            "number",
            "ciphertext",
            "domain",
        ] {
            let mut with = item();
            with[field] = json!("canary-7f3a");
            assert!(
                serde_json::from_value::<RemoteVaultItem>(with).is_err(),
                "{field}"
            );
        }
    }

    #[test]
    fn sending_without_a_tap_is_off_unless_said() {
        let mut without = item();
        without
            .as_object_mut()
            .unwrap()
            .remove("allowCrossMachineAutoTransfer");
        let read: RemoteVaultItem = serde_json::from_value(without).unwrap();
        assert!(!read.allow_cross_machine_auto_transfer);
    }

    #[test]
    fn debug_leaves_the_label_out() {
        let read: RemoteVaultItem = serde_json::from_value(item()).unwrap();
        assert!(!format!("{read:?}").contains("DEPLOY_KEY"));
    }
}
