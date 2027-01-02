//! Transport-agnostic browser tab lifecycle adapter (`TabLifecycleAdapter`) shared between
//! headless Chromium (`HeadlessChromiumLifecycle`) and the Chrome MV3 extension bridge
//! (`ChromeExtensionLifecycle`).

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::chrome_bridge::broker::ChromeBridgeError;

use super::stability::create_target_with_window_fallback;
use super::transport::{CdpError, CdpTarget, CdpTransport};

#[path = "lifecycle_chrome.rs"]
mod chrome;
pub use chrome::ChromeExtensionLifecycle;

/// Summary of one browser tab managed or discoverable by a [`TabLifecycleAdapter`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalTabSummary {
    pub external_tab_id: i64,
    pub window_id: i64,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    pub title: String,
    pub active: bool,
    pub pinned: bool,
    pub incognito: bool,
    pub discarded: bool,
    /// None when the browser did not say.
    pub window_minimized: Option<bool>,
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
    /// The extension could not do it, and nothing was opened or changed.
    #[error("the browser refused it: {0}")]
    NothingSent(String),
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
            Self::NothingSent(_) => "unavailable",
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
            ChromeBridgeError::Remote {
                code,
                message,
                nothing_sent,
                ..
            } => match code.as_str() {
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
                _ if nothing_sent => Self::NothingSent(format!("{code}: {message}")),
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

    /// Reads live metadata for one tracked tab (e.g. via `chrome.tabs.get`) without attaching the
    /// debugger. Returns `Ok(None)` when the backend does not implement single-tab queries.
    async fn get_tab(
        &self,
        _external_tab_id: i64,
        _deadline: Instant,
    ) -> Result<Option<ExternalTabSummary>, LifecycleError> {
        Ok(None)
    }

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
        let res = create_target_with_window_fallback(self.transport.as_ref(), url, None, deadline)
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
            pending_url: None,
            status: None,
            title: String::new(),
            active: true,
            pinned: false,
            incognito: false,
            discarded: false,
            window_minimized: Some(false),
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
                    pending_url: None,
                    status: None,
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
                    window_minimized: Some(false),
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
