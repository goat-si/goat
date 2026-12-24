//! What one machine asks another about its Vault. No request or answer here holds a secret value: a value travels only
//! as a sealed answer to a pending request ([PeerRpcBody::UiThreadControl] with an [EnvelopeDevice]).

use super::*;

/// Longest text in a request, for the origin and the ids.
const MAX_TEXT: usize = 2048;

/// What protects the machine that asks, as it says itself. Anything it leaves out counts as off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultAskerProtection {
    #[serde(default)]
    pub fence_enforced: bool,
    #[serde(default)]
    pub pen_lock_enabled: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum VaultPeerCall {
    /// Which items are saved for exactly this site. Answer: a list of [goat2_contracts::RemoteVaultItem].
    Locate { canonical_origin: String },
    /// Send an item once to a pending request of the machine that asks. That machine cannot vouch for a person, so this
    /// passes only by the rules for sending without one.
    TransferOnce {
        thread_id: ThreadId,
        request_id: goat2_contracts::RequestId,
        item_id: String,
        canonical_origin: String,
        #[serde(default)]
        protection: VaultAskerProtection,
    },
}

/// Without the site.
impl std::fmt::Debug for VaultPeerCall {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

impl VaultPeerCall {
    /// For the audit record.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Locate { .. } => "vault_peer:locate",
            Self::TransferOnce { .. } => "vault_peer:transfer_once",
        }
    }

    /// Whether it can change something, so that it finishes when the connection ends.
    pub fn writes(&self) -> bool {
        matches!(self, Self::TransferOnce { .. })
    }

    pub fn is_well_formed(&self) -> bool {
        let fits = |text: &str| (1..=MAX_TEXT).contains(&text.len());
        match self {
            Self::Locate { canonical_origin } => fits(canonical_origin),
            Self::TransferOnce {
                thread_id,
                request_id,
                item_id,
                canonical_origin,
                ..
            } => [
                thread_id.as_str(),
                request_id.as_str(),
                item_id,
                canonical_origin,
            ]
            .into_iter()
            .all(fits),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_that_is_not_stated_is_off() {
        let call: VaultPeerCall = serde_json::from_value(json!({
            "type": "transfer_once", "threadId": "t", "requestId": "r", "itemId": "i",
            "canonicalOrigin": "https://a.example",
        }))
        .unwrap();
        let VaultPeerCall::TransferOnce { protection, .. } = call else {
            panic!("transfer_once");
        };
        assert_eq!(protection, VaultAskerProtection::default());
        assert!(!protection.fence_enforced && !protection.pen_lock_enabled);
    }

    #[test]
    fn a_call_is_closed_bounded_and_prints_no_site() {
        let extra = json!({"type": "locate", "canonicalOrigin": "https://a.example", "value": "x"});
        assert!(serde_json::from_value::<VaultPeerCall>(extra).is_err());
        let call = |origin: String| VaultPeerCall::Locate {
            canonical_origin: origin,
        };
        assert!(call("https://a.example".into()).is_well_formed());
        assert!(!call(String::new()).is_well_formed());
        assert!(!call("a".repeat(MAX_TEXT + 1)).is_well_formed());
        assert!(!format!("{:?}", call("https://a.example".into())).contains("a.example"));
    }
}
