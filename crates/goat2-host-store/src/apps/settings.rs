//! What the owner set for one app: pins, connections, secrets and webhooks. They are in a table of their own, so an
//! older GOAT still opens the file. It updates an app without knowing them, so what protects a secret is compared
//! with the app whenever the secret is used ([AppRecord::vault_key]), not only when it is bound.

use std::collections::BTreeMap;

use goat2_contracts::goat_app::{
    GoatAppBridge, GoatAppRemoteMcp, GoatAppSecretTarget, GoatAppSidebarItem, GoatAppWebhookTarget,
};
use serde::{Deserialize, Serialize};

use super::{AppRecord, AppStoreError, invalid};

const MAX_VAULT_REF_BYTES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub rail_pinned: bool,
    pub sidebar_pinned: bool,
    /// The owner makes this copy their own, also before the first changed file.
    pub remixing: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<SentRows>,
    /// The owner's connections. None: the author's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) bridge: Option<GoatAppBridge>,
    secrets: BTreeMap<String, SecretBinding>,
    webhooks: BTreeMap<String, GoatAppWebhookTarget>,
}

/// Rows for the sidebar, and the version of the app that sent them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SentRows {
    bundle_id: String,
    items: Vec<GoatAppSidebarItem>,
}

/// A Vault key bound to a slot, and what the owner bound it for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SecretBinding {
    vault_key_ref: String,
    target: GoatAppSecretTarget,
    /// Where a bearer goes. None while the app has no server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
}

/// Where a window keeps an app at hand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinSlot {
    #[default]
    Rail,
    Sidebar,
}

/// What answers the tools of an app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runner {
    /// Its program on this machine.
    Program,
    /// Its server, wherever the owner lets it be.
    Server,
    /// Its page, while a window shows it.
    Page,
}

impl AppRecord {
    pub fn runner(&self) -> Runner {
        if self.manifest.runtime.sidecar.is_some() {
            Runner::Program
        } else if self.manifest.runtime.entry.is_none() || self.bridge().remote_mcp.is_some() {
            Runner::Server
        } else {
            Runner::Page
        }
    }

    /// Where the app connects once the owner allows it.
    pub fn bridge(&self) -> GoatAppBridge {
        // An address in a manifest that this build does not accept is not reached.
        let declared = || self.manifest.bridge().unwrap_or_default();
        self.settings.bridge.clone().unwrap_or_else(declared)
    }

    /// The server of the app, while the owner lets the app connect.
    pub fn server(&self) -> Option<GoatAppRemoteMcp> {
        let allowed = self.permissions.network;
        self.bridge().remote_mcp.filter(|_| allowed)
    }

    /// The origins the pages of the app may reach right now.
    pub fn origins(&self) -> Vec<String> {
        if self.permissions.network {
            self.bridge().network.allowlist
        } else {
            Vec::new()
        }
    }

    /// The Vault key bound to `slot`, while the app uses the slot for what the owner bound it for.
    pub fn vault_key(&self, slot: &str) -> Option<&str> {
        let binding = self.settings.secrets.get(slot)?;
        let same_use = self.manifest.secret_target(slot) == Some(binding.target);
        let same_place = binding.target != GoatAppSecretTarget::RemoteMcpBearer
            || (self.bridge().remote_mcp).is_none_or(|server| server.origin() == binding.origin);
        (same_use && same_place).then_some(binding.vault_key_ref.as_str())
    }

    /// Who the webhook `id` wakes, while the app still takes it.
    pub fn webhook_target(&self, id: &str) -> Option<&GoatAppWebhookTarget> {
        self.manifest.webhook(id)?;
        self.settings.webhooks.get(id)
    }

    /// The Vault key of every slot that has one.
    pub fn secret_bindings(&self) -> BTreeMap<String, String> {
        let slots = self.settings.secrets.keys();
        slots
            .filter_map(|slot| Some((slot.clone(), self.vault_key(slot)?.to_owned())))
            .collect()
    }

    pub(super) fn webhook_bindings(&self) -> BTreeMap<String, GoatAppWebhookTarget> {
        let hooks = self.settings.webhooks.keys();
        hooks
            .filter_map(|id| Some((id.clone(), self.webhook_target(id)?.clone())))
            .collect()
    }

    /// The rows the app sent. None: the ones of its manifest.
    pub fn sidebar_items(&self) -> Option<&Vec<GoatAppSidebarItem>> {
        let rows = self.settings.rows.as_ref();
        rows.filter(|rows| rows.bundle_id == self.bundle_id)
            .map(|rows| &rows.items)
    }

    /// Keeps the rows that the version `sent_by` sent, unless another one has taken its place since.
    pub fn show_rows(&mut self, sent_by: String, items: Vec<GoatAppSidebarItem>) {
        if sent_by == self.bundle_id {
            let bundle_id = sent_by;
            self.settings.rows = Some(SentRows { bundle_id, items });
        }
    }

    /// Allows or forbids the program of exactly the bundle that is installed.
    pub fn consent(&mut self, allowed: bool) {
        self.consented_bundle = allowed.then(|| self.bundle_id.clone());
    }

    pub fn pin(&mut self, slot: PinSlot, pinned: bool) -> Result<(), AppStoreError> {
        let (shows, pin) = match slot {
            PinSlot::Rail => (self.manifest.ui.is_some(), &mut self.settings.rail_pinned),
            PinSlot::Sidebar => (
                self.manifest.sidebar().is_some(),
                &mut self.settings.sidebar_pinned,
            ),
        };
        if pinned && !shows {
            return invalid("the app has nothing to show there");
        }
        *pin = pinned;
        Ok(())
    }

    /// Lets the app connect to `bridge` and nowhere else. An empty one takes the network away. A bearer stays with
    /// the origin it was bound for, and one of another origin is unbound. One that was bound before the app had any
    /// server gets the first one the owner names, but none that came with an update: the owner sees it as unbound.
    pub fn set_bridge(&mut self, bridge: GoatAppBridge) -> Result<(), AppStoreError> {
        let bridge = (self.manifest.owner_bridge(bridge)).or_else(|e| invalid(e.0))?;
        if let Some(origin) = bridge.remote_mcp.as_ref().and_then(|s| s.origin()) {
            let first = self.bridge().remote_mcp.is_none();
            self.settings.secrets.retain(|_, binding| {
                if binding.target != GoatAppSecretTarget::RemoteMcpBearer {
                    return true;
                }
                if first && binding.origin.is_none() {
                    binding.origin = Some(origin.clone());
                }
                binding.origin.as_ref() == Some(&origin)
            });
        }
        self.permissions.network = !bridge.is_empty();
        self.settings.bridge = Some(bridge);
        Ok(())
    }

    /// Binds a Vault key to `slot` by its name. None unbinds it.
    pub fn bind_secret(&mut self, slot: &str, key: Option<String>) -> Result<(), AppStoreError> {
        let Some(target) = self.manifest.secret_target(slot) else {
            return invalid("the app has no secret slot of this name");
        };
        let Some(vault_key_ref) = key else {
            self.settings.secrets.remove(slot);
            return Ok(());
        };
        if vault_key_ref.trim().is_empty() || vault_key_ref.len() > MAX_VAULT_REF_BYTES {
            return invalid("vaultKeyRef must be the name of a Vault key");
        }
        let server = self.bridge().remote_mcp;
        let server = server.filter(|_| target == GoatAppSecretTarget::RemoteMcpBearer);
        let binding = SecretBinding {
            vault_key_ref,
            target,
            origin: server.and_then(|server| server.origin()),
        };
        self.settings.secrets.insert(slot.to_owned(), binding);
        Ok(())
    }

    /// Names who the webhook `id` wakes. None unbinds it.
    pub fn bind_webhook(
        &mut self,
        id: &str,
        target: Option<GoatAppWebhookTarget>,
    ) -> Result<(), AppStoreError> {
        if self.manifest.webhook(id).is_none() {
            return invalid("the app has no webhook of this name");
        }
        match target {
            Some(target) => self.settings.webhooks.insert(id.to_owned(), target),
            None => self.settings.webhooks.remove(id),
        };
        Ok(())
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
