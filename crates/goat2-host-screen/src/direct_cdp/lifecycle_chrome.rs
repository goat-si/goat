//! Chrome MV3 extension implementation of [`TabLifecycleAdapter`] split from `lifecycle.rs`.

use super::{ExternalTabSummary, LifecycleError, TabLifecycleAdapter};
use crate::chrome_bridge::broker::ChromeBridgeBrokerHandle;
use crate::direct_cdp::transport::CdpTarget;
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::time::Instant;

/// Redacted active-tab metadata returned by `preview.follow_active` or `active_tab.changed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ActiveTabSnapshot {
    pub(crate) tab_id: i64,
    pub(crate) window_id: i64,
    pub(crate) url: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) sensitive: bool,
    pub(crate) incognito: bool,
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

    pub(crate) async fn preview_start(
        &self,
        external_tab_id: i64,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let _ = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "preview.start",
                json!({ "externalTabId": external_tab_id, "tabId": external_tab_id }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    pub(crate) async fn preview_stop(
        &self,
        external_tab_id: Option<i64>,
        deadline: Instant,
    ) -> Result<(), LifecycleError> {
        let payload = match external_tab_id {
            Some(id) => json!({ "externalTabId": id, "tabId": id }),
            None => json!({}),
        };
        let _ = self
            .broker
            .send_lifecycle_req(&self.profile_key, "preview.stop", payload, deadline)
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        Ok(())
    }

    pub(crate) async fn preview_follow_active(
        &self,
        enabled: bool,
        deadline: Instant,
    ) -> Result<Option<ActiveTabSnapshot>, LifecycleError> {
        let val = self
            .broker
            .send_lifecycle_req(
                &self.profile_key,
                "preview.follow_active",
                json!({ "enabled": enabled }),
                deadline,
            )
            .await
            .map_err(LifecycleError::from_bridge_error)?;
        let active = val.get("activeTab").and_then(|tab| {
            let tab_id = tab.get("tabId").and_then(Value::as_i64)?;
            Some(ActiveTabSnapshot {
                tab_id,
                window_id: tab.get("windowId").and_then(Value::as_i64).unwrap_or(0),
                url: tab.get("url").and_then(Value::as_str).map(str::to_owned),
                status: tab.get("status").and_then(Value::as_str).map(str::to_owned),
                sensitive: tab
                    .get("sensitive")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                incognito: tab
                    .get("incognito")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        });
        Ok(active)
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
        window_minimized: tab.get("windowMinimized").and_then(Value::as_bool),
        group_id: tab.get("groupId").and_then(Value::as_i64),
        agent_owned: tab
            .get("agentOwned")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}
