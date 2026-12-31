//! What a manifest declares beyond the app's own pages: the server it uses, the places it may reach, the
//! secrets it asks for and the webhooks it takes.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use url::{Host, Url};

use super::rules::plain;
use super::{GoatAppInvalid, GoatAppManifest, GoatAppMcp, invalid};
use crate::{BotId, ThreadId};

const MAX_ORIGINS: usize = 32;
const MAX_SLOTS: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GoatAppRemoteAuth {
    #[serde(rename = "bearer_secret")]
    BearerSecret,
    /// The slot holds an OAuth 2 access token.
    #[serde(rename = "oauth2")]
    OAuth2,
}

/// The MCP server of an app that runs somewhere else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppRemoteMcp {
    pub url: String,
    pub auth: GoatAppRemoteAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_slot: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoatAppNetwork {
    /// The https origins the app may reach.
    pub allowlist: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoatAppSecretTarget {
    /// Sent to the app's own server as `Authorization: Bearer`.
    RemoteMcpBearer,
    /// A variable of the app's program. The slot is its name.
    SidecarEnv,
    /// The key that signs the app's webhooks.
    WebhookHmac,
}

/// A secret the app asks for. Its value is never in a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppSecretSlot {
    pub slot: String,
    #[serde(default)]
    pub label: String,
    pub target: GoatAppSecretTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoatAppWebhook {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The slot of the key its requests are signed with.
    pub secret_slot: String,
}

/// Who wakes up when a webhook comes in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum GoatAppWebhookTarget {
    Bot { bot_id: BotId },
    Thread { thread_id: ThreadId },
}

/// Where an app connects. What the owner sets lies over what the manifest says.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GoatAppBridge {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_mcp: Option<GoatAppRemoteMcp>,
    pub network: GoatAppNetwork,
}

/// A name anybody can look up. An address, a bare name and the endings of private networks are not. A URL may hold
/// signs such as `;` in its host, and these names become part of a page's policy, so only plain ones pass.
fn is_public_name(host: Option<Host<&str>>) -> bool {
    const PRIVATE: [&str; 7] = [
        ".localhost",
        ".local",
        ".internal",
        ".home.arpa",
        ".lan",
        ".test",
        ".invalid",
    ];
    let Some(Host::Domain(name)) = host else {
        return false;
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.');
    name.contains('.')
        && !name.ends_with('.')
        && name.bytes().all(plain)
        && !PRIVATE.iter().any(|end| name.ends_with(end))
}

/// `text` as a URL when everybody reads it the same way: no user, query, fragment or wildcard, and a host right after
/// `://`, because a browser skips every slash there.
fn plain_url(text: &str) -> Option<Url> {
    let odd = |c: char| c.is_whitespace() || c.is_control() || "\\*?#".contains(c);
    let (scheme, rest) = text.split_once("://")?;
    let authority = rest.split('/').next()?;
    if text.contains(odd)
        || authority.is_empty()
        || authority.contains(['@', '%', ','])
        || authority.ends_with(':')
    {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let nobody = url.username().is_empty() && url.password().is_none();
    (nobody && scheme.eq_ignore_ascii_case(url.scheme())).then_some(url)
}

/// `https://name[:port]` as a browser writes it, or none when it is no public https origin.
fn public_https_origin(text: &str) -> Option<String> {
    let url = plain_url(text)?;
    (url.scheme() == "https" && url.path() == "/" && is_public_name(url.host()))
        .then(|| url.origin().ascii_serialization())
}

impl GoatAppRemoteMcp {
    /// The origin its secret belongs to.
    pub fn origin(&self) -> Option<String> {
        Some(plain_url(&self.url)?.origin().ascii_serialization())
    }

    fn is_public(&self) -> bool {
        plain_url(&self.url)
            .is_some_and(|url| url.scheme() == "https" && is_public_name(url.host()))
    }

    /// Whether it is a server on this machine. Only the owner may name one ([GoatAppManifest::owner_bridge]).
    pub fn is_loopback(&self) -> bool {
        plain_url(&self.url).is_some_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && match url.host() {
                    Some(Host::Domain(name)) => name == "localhost",
                    Some(Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(Host::Ipv6(ip)) => ip.is_loopback(),
                    None => false,
                }
        })
    }
}

impl GoatAppBridge {
    /// The bridge with its origins as a browser writes them, the server's own among them, and with the slot of the
    /// server's secret, also when nobody named it.
    fn checked(
        mut self,
        manifest: &GoatAppManifest,
        by_owner: bool,
    ) -> Result<Self, GoatAppInvalid> {
        let mut allowlist = Vec::new();
        for text in &self.network.allowlist {
            let Some(origin) = public_https_origin(text) else {
                return invalid(format!(
                    "network.allowlist takes origins such as https://example.com, not {text:?}"
                ));
            };
            if !allowlist.contains(&origin) {
                allowlist.push(origin);
            }
        }
        if let Some(server) = &mut self.remote_mcp {
            if manifest.runtime.sidecar.is_some() {
                return invalid("the program of an app answers its tools, so it has no remoteMcp");
            }
            if server.is_public() {
                allowlist.extend(server.origin().filter(|own| !allowlist.contains(own)));
            } else if !(by_owner && server.is_loopback()) {
                return invalid(
                    "remoteMcp.url must be an https address with a public name and without a query",
                );
            }
            let slot = manifest.bearer_slot(server).map(str::to_owned);
            if server.secret_slot.is_some() && slot.is_none() {
                return invalid(
                    "remoteMcp.secretSlot must be a remote_mcp_bearer secret of the app",
                );
            }
            server.secret_slot = slot;
        }
        if allowlist.len() > MAX_ORIGINS {
            return invalid(format!(
                "network.allowlist has at most {MAX_ORIGINS} origins"
            ));
        }
        let network = GoatAppNetwork { allowlist };
        Ok(Self { network, ..self })
    }

    pub fn is_empty(&self) -> bool {
        self.remote_mcp.is_none() && self.network.allowlist.is_empty()
    }

    /// Whether everything this one reaches is also in `other`.
    pub fn is_within(&self, other: &Self) -> bool {
        let mut origins = self.network.allowlist.iter();
        (self.remote_mcp.is_none() || self.remote_mcp == other.remote_mcp)
            && origins.all(|origin| other.network.allowlist.contains(origin))
    }
}

/// `a-z`, `A-Z`, `0-9`, `-` and `_`: safe in a path and in a message.
fn is_token(text: &str) -> bool {
    let part = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    (1..=64).contains(&text.len()) && text.bytes().all(part)
}

/// Whether an app may name a variable of its program so. The host's own and those of a loader are not for apps.
fn is_app_variable(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    let reserved = ["GOAT", "T3", "LD_", "DYLD_", "ELECTRON_"];
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.contains('-')
        && !matches!(upper.as_str(), "PATH" | "HOME" | "SHELL" | "TMPDIR")
        && !reserved.iter().any(|start| upper.starts_with(start))
}

impl GoatAppManifest {
    /// Where the author says the app connects.
    pub fn bridge(&self) -> Result<GoatAppBridge, GoatAppInvalid> {
        let declared = GoatAppBridge {
            remote_mcp: self.runtime.remote_mcp.clone(),
            network: self.network.clone().unwrap_or_default(),
        };
        declared.checked(self, false)
    }

    /// `bridge` as the owner of this app sets it. Only the owner may name a server on this machine.
    pub fn owner_bridge(&self, bridge: GoatAppBridge) -> Result<GoatAppBridge, GoatAppInvalid> {
        bridge.checked(self, true)
    }

    /// The manifest as a window reads it: with the places the app connects to by `bridge`, and with an empty list of
    /// tools when it has none.
    pub fn for_window(mut self, bridge: &GoatAppBridge) -> Self {
        if !bridge.is_empty() || self.runtime.remote_mcp.is_some() || self.network.is_some() {
            self.runtime.remote_mcp = bridge.remote_mcp.clone();
            self.network = Some(bridge.network.clone());
        }
        let slug = &self.slug;
        self.mcp.get_or_insert_with(|| GoatAppMcp {
            namespace: format!("app.{slug}"),
            tools: Vec::new(),
        });
        self
    }

    pub fn secret_target(&self, slot: &str) -> Option<GoatAppSecretTarget> {
        let found = self.secrets.iter().find(|secret| secret.slot == slot);
        found.map(|secret| secret.target)
    }

    pub fn webhook(&self, id: &str) -> Option<&GoatAppWebhook> {
        self.webhooks.iter().find(|hook| hook.id == id)
    }

    /// The slot whose value goes to `server`: the one it names, or the only one there is.
    pub fn bearer_slot(&self, server: &GoatAppRemoteMcp) -> Option<&str> {
        let bearer = |s: &&GoatAppSecretSlot| s.target == GoatAppSecretTarget::RemoteMcpBearer;
        let mut slots = self.secrets.iter().filter(bearer);
        let slot = match &server.secret_slot {
            Some(named) => slots.find(|secret| secret.slot == *named),
            None => slots.next().filter(|_| slots.next().is_none()),
        };
        slot.map(|secret| secret.slot.as_str())
    }

    /// Whether the app has something to do without a page or a program of its own.
    pub(super) fn is_bridge(&self) -> bool {
        let bearer = |s: &GoatAppSecretSlot| s.target == GoatAppSecretTarget::RemoteMcpBearer;
        self.runtime.remote_mcp.is_some()
            || !self.webhooks.is_empty()
            || self.secrets.iter().any(bearer)
    }

    pub(super) fn validate_bridge(&self) -> Result<(), GoatAppInvalid> {
        if self.secrets.len() > MAX_SLOTS || self.webhooks.len() > MAX_SLOTS {
            return invalid(format!(
                "an app has at most {MAX_SLOTS} secrets and {MAX_SLOTS} webhooks"
            ));
        }
        let mut slots = BTreeSet::new();
        for secret in &self.secrets {
            if !is_token(&secret.slot) || !slots.insert(&secret.slot) {
                return invalid("secret slots must be distinct, in a-z, A-Z, 0-9, - and _");
            }
            if secret.target == GoatAppSecretTarget::SidecarEnv && !is_app_variable(&secret.slot) {
                return invalid(format!(
                    "the sidecar_env slot {} cannot be the name of a variable",
                    secret.slot
                ));
            }
            plain("a secret label", &secret.label, 80)?;
        }
        let mut hooks = BTreeSet::new();
        for hook in &self.webhooks {
            if !is_token(&hook.id) || !hooks.insert(&hook.id) {
                return invalid("webhook ids must be distinct, in a-z, A-Z, 0-9, - and _");
            }
            plain(
                "a webhook label",
                hook.label.as_deref().unwrap_or_default(),
                80,
            )?;
            if self.secret_target(&hook.secret_slot) != Some(GoatAppSecretTarget::WebhookHmac) {
                return invalid(format!(
                    "the webhook {} needs a secretSlot with the target webhook_hmac",
                    hook.id
                ));
            }
        }
        self.bridge().map(drop)
    }
}

#[cfg(test)]
#[path = "bridge_tests.rs"]
mod tests;
