//! Vault items on other machines: what may be said about them, and when one may be sent once.
//!
//! A Vault never leaves its machine. The owner of an item describes it by metadata only, and sends a value only as a
//! sealed answer to one pending request ([send]).

pub mod host;
pub mod peer;
pub mod send;

use goat2_contracts::{
    MAX_REMOTE_VAULT_ITEMS, ManagedSecretEntry, RemoteVaultItem, RemoteVaultItemKind,
    SecretSourceKind,
};
use goat2_host_peer::rpc::VaultAskerProtection;

/// Longest name shown on another machine.
const MAX_LABEL_CHARS: usize = 128;

/// The items of this machine's Vault for one site, as another machine may see them. entries comes from
/// [goat2_host_secrets::ManagedSecretsVault::items_for_origin]. The description stays here, because people write user
/// names in it.
pub fn describe(
    entries: Vec<ManagedSecretEntry>,
    canonical_origin: &str,
    host_id: &str,
    host_name: &str,
) -> Vec<RemoteVaultItem> {
    entries
        .into_iter()
        .filter(|entry| entry.source == SecretSourceKind::LocalVault)
        .take(MAX_REMOTE_VAULT_ITEMS)
        .map(|entry| RemoteVaultItem {
            item_id: entry.id,
            label: entry.name,
            canonical_origin: canonical_origin.to_owned(),
            kind: RemoteVaultItemKind::Secret,
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            updated_at: entry.rotated_at.unwrap_or(entry.created_at),
            allow_cross_machine_auto_transfer: entry.allow_cross_machine_auto_transfer,
        })
        .collect()
}

/// What another machine answered, made safe to show. It may only speak for itself and for the site it was asked about.
pub fn accept(
    items: Vec<RemoteVaultItem>,
    canonical_origin: &str,
    host_id: &str,
    host_name: &str,
) -> Vec<RemoteVaultItem> {
    items
        .into_iter()
        .filter(|item| item.canonical_origin == canonical_origin && !item.item_id.is_empty())
        .take(MAX_REMOTE_VAULT_ITEMS)
        .map(|item| RemoteVaultItem {
            label: one_line(&item.label),
            host_id: host_id.to_owned(),
            host_name: host_name.to_owned(),
            ..item
        })
        .collect()
}

/// Without characters that break a line or change the direction of the text around it.
fn one_line(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(MAX_LABEL_CHARS)
        .collect()
}

/// Everything that must be true before an item is sent without a person on its machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WithoutPerson {
    /// The Vault fence holds for every agent on the machine that has the item.
    pub fence_here: bool,
    pub pen_lock_here: bool,
    /// As the machine that asks states it.
    pub asker: VaultAskerProtection,
    /// The person allowed it for this item.
    pub item_allows: bool,
    /// The value can only be filled into a page, never written to a file or an environment.
    pub fill_only: bool,
}

impl WithoutPerson {
    pub fn allowed(&self) -> bool {
        let Self {
            fence_here,
            pen_lock_here,
            asker:
                VaultAskerProtection {
                    fence_enforced,
                    pen_lock_enabled,
                },
            item_allows,
            fill_only,
        } = *self;
        fence_here
            && fence_enforced
            && pen_lock_here
            && pen_lock_enabled
            && item_allows
            && fill_only
    }
}

#[cfg(test)]
mod tests;
