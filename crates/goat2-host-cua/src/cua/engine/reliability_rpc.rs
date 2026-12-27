//! Helper RPC coordination for PRD Part 4 reliability features:
//! - Menubar AX shortcut cache refresh (wired automatically on observe)
//! - Structured AX text read via the TCC-granted macOS helper (with full enabled/stop/lock/excluded gates)
//! - Host-managed `SCRecordingOutput` native recording lifecycle & abort hooks.

use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::cua::desktop::ax_text::StructuredTextRead;
use crate::cua::desktop::menubar_shortcuts::MenubarShortcutCache;
use crate::cua::manifest::is_excluded_application;
use crate::cua::native_recording::{NativeRecordingRequest, validate_start_request};
use crate::cua::pid_ownership::is_host_owned_pid;

impl CuaAppEngine {
    /// Populates `bound.menubar_shortcuts` once per bound window when running through a macOS
    /// helper that advertises `"menubarShortcuts"`. Bounded to 500 ms and non-fatal so live
    /// observation never stalls if the app exposes no menubar.
    pub(super) async fn refresh_menubar_shortcuts_if_needed(
        &self,
        inner: &mut Inner,
        key: &(ThreadId, String),
        pid: u64,
    ) {
        let needs_refresh = inner
            .bound
            .get(key)
            .is_some_and(|b| b.menubar_shortcuts.is_none());
        if !needs_refresh || pid <= 1 {
            return;
        }
        let helper_bundle = inner.driver.as_ref().and_then(|d| {
            let h = d.helper()?;
            h.features
                .iter()
                .any(|f| f == "menubarShortcuts" || f == "axReliability")
                .then(|| h.bundle_id.clone())
        });
        let Some(bundle_id) = helper_bundle else {
            return;
        };
        let Ok(reply) = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(
                &bundle_id,
                "menubarShortcuts",
                json!({ "pid": pid }),
                Duration::from_millis(500),
            )
            .await
        else {
            return;
        };
        if let Some(cache) = MenubarShortcutCache::from_helper_json(&reply)
            && let Some(bound) = inner.bound.get_mut(key)
        {
            bound.menubar_shortcuts = Some(cache);
        }
    }

    /// Best-effort abort + unlink of any active native recording across all live helper services.
    pub(super) async fn abort_active_recordings(&self, reason: &str) {
        {
            let inner = self.inner.lock().await;
            let _ = inner.active_recordings.take_active();
        }
        crate::cua::helper::HelperServiceManager::global()
            .abort_all_recordings(reason)
            .await;
    }
}
