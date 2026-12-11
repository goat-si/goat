//! Transport-agnostic browser tab lifecycle adapter (`TabLifecycleAdapter`) shared between
//! headless Chromium (`HeadlessChromiumLifecycle`) and the Chrome MV3 extension bridge
//! (`ChromeExtensionLifecycle`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::chrome_bridge::broker::{ChromeBridgeBrokerHandle, ChromeBridgeError};

use super::transport::{CdpError, CdpTarget, CdpTransport};

/// Summary of one browser tab managed or discoverable by a [`TabLifecycleAdapter`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTabSummary {
    pub external_tab_id: i64,
    pub window_id: i64,
    pub url: String,
    pub title: String,
    pub active: bool,
    pub pinned: bool,
    pub incognito: bool,
    pub discarded: bool,
    pub window_minimized: bool,
    pub group_id: Option<i64>,
    pub agent_owned: bool,
}

/// Structured lifecycle errors mapping directly to wire refusal codes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LifecycleError {
    #[error("chrome extension is not connected")]
    NotConnected,
    #[error("multiple chrome profiles connected; specify a profile")]
    ProfileSelectionRequired(Vec<String>),
    #[error("tab URL or title drifted since discovery (stale_tab_mention)")]
    StaleTabMention,
    #[error("tab is currently controlled by the user (user_in_control)")]
    UserInControl,
    #[error("DevTools is open on this tab (devtools_open)")]
    DevtoolsOpen,
    #[error("tab is closed")]
    TabClosed,
    #[error("tab is discarded by Chrome; reload or navigate first")]
    TabDiscarded,
    #[error("restricted browser URL refused")]
    RestrictedUrl,
    #[error("blocked browser host refused")]
    BlockedHost,
    #[error("foreign extension iframe conflict on debugger attach")]
    ForeignExtensionConflict,
    #[error("cannot close a user-owned tab without explicit authorization")]
    UserOwnedTab,
    #[error("lifecycle operation timed out")]
    Timeout,
    #[error("lifecycle protocol error: {0}")]
    Protocol(String),
}

impl LifecycleError {
    pub fn wire_code(&self) -> &'static str {
        match self {
            Self::NotConnected => "extension_not_connected",
            Self::ProfileSelectionRequired(_) => "profile_selection_required",
            Self::StaleTabMention => "stale_tab_mention",
            Self::UserInControl => "user_in_control",
            Self::DevtoolsOpen => "devtools_open",
            Self::TabClosed => "tab_closed",
            Self::TabDiscarded => "tab_discarded",
            Self::RestrictedUrl => "restricted_url",
            Self::BlockedHost => "blocked_host",
            Self::ForeignExtensionConflict => "foreign_extension_conflict",
            Self::UserOwnedTab => "user_owned_tab",
            Self::Timeout => "timeout",
            Self::Protocol(_) => "protocol_error",
        }
    }

    pub fn from_bridge_error(err: ChromeBridgeError) -> Self {
        match err {
            ChromeBridgeError::ExtensionNotConnected | ChromeBridgeError::ProfileNotFound(_) => {
                Self::NotConnected
            }
            ChromeBridgeError::ProfileSelectionRequired { profiles } => {
                Self::ProfileSelectionRequired(
                    profiles.into_iter().map(|p| p.profile_label).collect(),
                )
            }
            ChromeBridgeError::Timeout => Self::Timeout,
            ChromeBridgeError::Disconnected => Self::NotConnected,
            ChromeBridgeError::Remote { code, message, .. } => match code.as_str() {
                "stale_tab_mention" => Self::StaleTabMention,
                "user_in_control" => Self::UserInControl,
                "devtools_open" => Self::DevtoolsOpen,
                "tab_closed" => Self::TabClosed,
                "tab_discarded" => Self::TabDiscarded,
                "restricted_url" => Self::RestrictedUrl,
                "blocked_host" => Self::BlockedHost,
                "foreign_extension_conflict" => Self::ForeignExtensionConflict,
                "user_owned_tab" => Self::UserOwnedTab,
                "extension_not_connected" => Self::NotConnected,
                _ => Self::Protocol(format!("{code}: {message}")),
            },
            ChromeBridgeError::Framing(msg) | ChromeBridgeError::Startup(msg) => {
                Self::Protocol(msg)
            }
        }
    }
}

/// Abstract tab/window/group/download lifecycle boundary between shared `direct_cdp` logic and
/// backend-specific tab management (headless browser-level CDP vs Chrome MV3 `chrome.tabs` API).
#[async_trait]
pub trait TabLifecycleAdapter: Send + Sync {
    /// Opens a new tab, optionally grouping it into the session's agent tab group.
    async fn open_tab(
        &self,
        thread_key: &str,
        url: &str,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError>;

    /// Lists visible non-incognito tabs (for user-tab discovery / claiming).
    async fn list_tabs(&self, deadline: Instant)
    -> Result<Vec<ExternalTabSummary>, LifecycleError>;

    /// Claims an existing user tab WITHOUT forcibly moving it into an agent tab group.
    /// Fails closed with [`LifecycleError::StaleTabMention`] if `expected_url` or `expected_title` drifted.
    async fn claim_user_tab(
        &self,
        thread_key: &str,
        external_tab_id: i64,
        expected_url: Option<&str>,
        expected_title: Option<&str>,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError>;

    /// Lazily attaches CDP debugger to a tab (ref-counted / serialized per tab).
    async fn attach_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<CdpTarget, LifecycleError>;

    /// Detaches CDP debugger (e.g. idle timeout, turn end, human yield).
    async fn detach_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<(), LifecycleError>;

    /// Closes an agent-opened tab (ungrouping first so Saved Tab Groups leave no orphan chips).
    /// Refuses to close a user-owned claimed tab unless explicitly authorized.
    async fn close_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<(), LifecycleError>;

    /// Arms a bounded post-action download isolation window (e.g., 30 s) on MV3.
    async fn arm_download_guard(
        &self,
        external_tab_id: i64,
        session_slug: &str,
        duration_ms: u64,
        deadline: Instant,
    ) -> Result<(), LifecycleError>;

    /// Notifies extension that an agent turn ended so idle debugger attachments can release cleanly.
    async fn notify_turn_ended(
        &self,
        thread_key: &str,
        deadline: Instant,
    ) -> Result<(), LifecycleError>;

    /// Installs or updates blocked-host dynamic session rules (defense-in-depth alongside Fetch.enable).
    async fn sync_blocked_hosts(
        &self,
        hosts: &[String],
        deadline: Instant,
    ) -> Result<(), LifecycleError>;
}

/// Headless Chromium implementation backed by browser-root CDP (`Target.*`).
pub struct HeadlessChromiumLifecycle {
    transport: Arc<dyn CdpTransport>,
}

impl HeadlessChromiumLifecycle {
    pub fn new(transport: Arc<dyn CdpTransport>) -> Self {
        Self { transport }
    }
}

fn map_cdp_err(err: CdpError) -> LifecycleError {
    match err {
        CdpError::Timeout => LifecycleError::Timeout,
        CdpError::Closed | CdpError::Connect => LifecycleError::NotConnected,
        CdpError::Protocol { code, message } => {
            LifecycleError::Protocol(format!("{code}: {message}"))
        }
    }
}

#[async_trait]
impl TabLifecycleAdapter for HeadlessChromiumLifecycle {
    async fn open_tab(
        &self,
        _thread_key: &str,
        url: &str,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        let res = self
            .transport
            .call(
                &CdpTarget::browser(),
                "Target.createTarget",
                json!({ "url": url }),
                deadline,
            )
            .await
            .map_err(map_cdp_err)?;
        let target_id = res
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| LifecycleError::Protocol("missing targetId".to_owned()))?;
        let synthetic_id = hash_target_id(target_id);
        Ok(ExternalTabSummary {
            external_tab_id: synthetic_id,
            window_id: 0,
            url: url.to_owned(),
            title: String::new(),
            active: true,
            pinned: false,
            incognito: false,
            discarded: false,
            window_minimized: false,
            group_id: None,
            agent_owned: true,
        })
    }

    async fn list_tabs(
        &self,
        deadline: Instant,
    ) -> Result<Vec<ExternalTabSummary>, LifecycleError> {
        let res = self
            .transport
            .call(
                &CdpTarget::browser(),
                "Target.getTargets",
                json!({}),
                deadline,
            )
            .await
            .map_err(map_cdp_err)?;
        let mut out = Vec::new();
        if let Some(infos) = res.get("targetInfos").and_then(Value::as_array) {
            for info in infos {
                if info.get("type").and_then(Value::as_str) != Some("page") {
                    continue;
                }
                let Some(target_id) = info.get("targetId").and_then(Value::as_str) else {
                    continue;
                };
                out.push(ExternalTabSummary {
                    external_tab_id: hash_target_id(target_id),
                    window_id: 0,
                    url: info
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    title: info
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    active: info
                        .get("attached")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    pinned: false,
                    incognito: false,
                    discarded: false,
                    window_minimized: false,
                    group_id: None,
                    agent_owned: true,
                });
            }
        }
        Ok(out)
    }

    async fn claim_user_tab(
        &self,
        _thread_key: &str,
        _external_tab_id: i64,
        _expected_url: Option<&str>,
        _expected_title: Option<&str>,
        _deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        Err(LifecycleError::Protocol(
            "headless Chromium has no external user tabs to claim".to_owned(),
        ))
    }

    async fn attach_tab(
        &self,
        external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<CdpTarget, LifecycleError> {
        Ok(CdpTarget::chrome_tab(external_tab_id, None))
    }

    async fn detach_tab(
        &self,
        _external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn close_tab(
        &self,
        _external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn arm_download_guard(
        &self,
        _external_tab_id: i64,
        _session_slug: &str,
        _duration_ms: u64,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn notify_turn_ended(
        &self,
        _thread_key: &str,
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }

    async fn sync_blocked_hosts(
        &self,
        _hosts: &[String],
        _deadline: Instant,
    ) -> Result<(), LifecycleError> {
        Ok(())
    }
}

fn hash_target_id(target_id: &str) -> i64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in target_id.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash & 0x7fff_ffff_ffff_ffff) as i64
}

/// Chrome MV3 extension implementation backed by [`ChromeBridgeBrokerHandle`].
pub struct ChromeExtensionLifecycle {
    broker: ChromeBridgeBrokerHandle,
    profile_key: String,
}

impl ChromeExtensionLifecycle {
    pub fn new(broker: ChromeBridgeBrokerHandle, profile_key: impl Into<String>) -> Self {
        Self {
            broker,
            profile_key: profile_key.into(),
        }
    }

    pub fn profile_key(&self) -> &str {
        &self.profile_key
    }

    /// Claim an existing user tab in-place, forwarding `expectedUrl`, `expectedOrigin`, and
    /// `expectedTitle` staleness guards (`stale_tab_mention` on drift).
    pub async fn claim_user_tab_with_origin(
        &self,
        thread_key: &str,
        external_tab_id: i64,
        expected_url: Option<&str>,
        expected_origin: Option<&str>,
        expected_title: Option<&str>,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        let mut payload = json!({
            "threadKey": thread_key,
            "externalTabId": external_tab_id,
            "tabId": external_tab_id,
        });
        if let Some(obj) = payload.as_object_mut() {
            if let Some(url) = expected_url {
                obj.insert("expectedUrl".to_owned(), Value::String(url.to_owned()));
            }
            if let Some(origin) = expected_origin {
                obj.insert(
                    "expectedOrigin".to_owned(),
                    Value::String(origin.to_owned()),
                );
            }
            if let Some(title) = expected_title {
                obj.insert("expectedTitle".to_owned(), Value::String(title.to_owned()));
            }
        }
        let val = self
            .broker
            .send_lifecycle_req(&self.profile_key, "claim_user_tab", payload, deadline)
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        parse_tab_summary(&val)
    }
}

#[async_trait]
impl TabLifecycleAdapter for ChromeExtensionLifecycle {
    async fn open_tab(
        &self,
        thread_key: &str,
        url: &str,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        let val = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "open_tab",
                json!({ "threadKey": thread_key, "url": url }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        parse_tab_summary(&val)
    }

    async fn list_tabs(
        &self,
        deadline: Instant,
    ) -> Result<Vec<ExternalTabSummary>, LifecycleError> {
        let val = self
            .broker
            .send_lifecycle_req(&self.profile_key, "list_tabs", json!({}), deadline)
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        let arr = val
            .get("tabs")
            .and_then(Value::as_array)
            .or_else(|| val.as_array())
            .ok_or_else(|| LifecycleError::Protocol("invalid list_tabs response".to_owned()))?;
        arr.iter().map(parse_tab_summary).collect()
    }

    async fn claim_user_tab(
        &self,
        thread_key: &str,
        external_tab_id: i64,
        expected_url: Option<&str>,
        expected_title: Option<&str>,
        deadline: Instant,
    ) -> Result<ExternalTabSummary, LifecycleError> {
        let mut payload = json!({
            "threadKey": thread_key,
            "externalTabId": external_tab_id,
            "tabId": external_tab_id,
        });
        if let Some(obj) = payload.as_object_mut() {
            if let Some(url) = expected_url {
                obj.insert("expectedUrl".to_owned(), Value::String(url.to_owned()));
            }
            if let Some(title) = expected_title {
                obj.insert("expectedTitle".to_owned(), Value::String(title.to_owned()));
            }
        }
        let val = self
            .broker
            .send_lifecycle_req(&self.profile_key, "claim_user_tab", payload, deadline)
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        parse_tab_summary(&val)
    }

    async fn attach_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<CdpTarget, LifecycleError> {
        let val = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "attach_tab",
                json!({ "externalTabId": external_tab_id, "tabId": external_tab_id }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        let session_id = val
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(CdpTarget::chrome_tab(external_tab_id, session_id))
    }

    async fn detach_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "detach_tab",
                json!({ "externalTabId": external_tab_id, "tabId": external_tab_id }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    async fn close_tab(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "close_tab",
                json!({ "externalTabId": external_tab_id, "tabId": external_tab_id }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    async fn arm_download_guard(
        &self,
        external_tab_id: i64,
        session_slug: &str,
        duration_ms: u64,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "arm_download_guard",
                json!({
                    "externalTabId": external_tab_id,
                    "tabId": external_tab_id,
                    "sessionSlug": session_slug,
                    "durationMs": duration_ms,
                }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    async fn notify_turn_ended(
        &self,
        thread_key: &str,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "notify_turn_ended",
                json!({ "threadKey": thread_key }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    async fn sync_blocked_hosts(
        &self,
        hosts: &[String],
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "sync_blocked_hosts",
                json!({ "hosts": hosts }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }
}

fn parse_tab_summary(val: &Value) -> Result<ExternalTabSummary, LifecycleError> {
    let tab = val.get("tab").unwrap_or(val);
    let external_tab_id = tab
        .get("externalTabId")
        .or_else(|| tab.get("tabId"))
        .and_then(Value::as_i64)
        .ok_or_else(|| {
            LifecycleError::Protocol("missing externalTabId in tab summary".to_owned())
        })?;
    Ok(ExternalTabSummary {
        external_tab_id,
        window_id: tab.get("windowId").and_then(Value::as_i64).unwrap_or(0),
        url: tab
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        title: tab
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        active: tab.get("active").and_then(Value::as_bool).unwrap_or(false),
        pinned: tab.get("pinned").and_then(Value::as_bool).unwrap_or(false),
        incognito: tab
            .get("incognito")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        discarded: tab
            .get("discarded")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        window_minimized: tab
            .get("windowMinimized")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        group_id: tab.get("groupId").and_then(Value::as_i64),
        agent_owned: tab
            .get("agentOwned")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}
