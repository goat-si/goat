//! Helper RPCs refresh AX shortcuts on observe, gate structured text reads on enablement, stop,
//! lock and exclusion checks, and manage `SCRecordingOutput` recording and abort.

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
        let Some((needs_refresh, target_app)) = inner.bound.get(key).map(|b| {
            (
                b.menubar_shortcuts.is_none(),
                b.bundle_id.as_deref().unwrap_or(&b.app_id).to_owned(),
            )
        }) else {
            return;
        };
        if !needs_refresh
            || pid <= 1
            || u32::try_from(pid).is_ok_and(is_host_owned_pid)
            || is_excluded_application(&target_app)
        {
            return;
        }
        let admitted_apps: Vec<String> = inner.admitted.iter().cloned().collect();
        if admitted_apps.is_empty() {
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
                json!({ "pid": pid, "apps": admitted_apps }),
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

    /// Explicitly refreshes the cached menubar AX shortcuts for `(thread, target_id)`.
    pub async fn refresh_menubar_shortcuts(
        &self,
        thread: &ThreadId,
        target_id: &str,
    ) -> Result<usize, AppError> {
        let (pid, target_app, helper_bundle, admitted_apps) = {
            let inner = self.inner.lock().await;
            let bound = inner
                .bound
                .get(&(thread.clone(), target_id.to_owned()))
                .ok_or_else(super::errors_redaction::not_bound)?;
            let bundle = inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.bundle_id.clone());
            let app = bound
                .bundle_id
                .as_deref()
                .unwrap_or(&bound.app_id)
                .to_owned();
            let admitted: Vec<String> = inner.admitted.iter().cloned().collect();
            (bound.pid, app, bundle, admitted)
        };
        if u32::try_from(pid).is_ok_and(is_host_owned_pid) {
            return Err(not_sent(
                "app_excluded",
                "GOAT's own processes are excluded from menubar shortcut reads.",
                "Target an approved external application window.",
            ));
        }
        if is_excluded_application(&target_app) {
            if crate::cua::manifest::is_script_runner_bundle(&target_app) {
                return Err(script_runner_excluded_error());
            }
            return Err(not_sent(
                "app_excluded",
                "This application is excluded from menubar shortcut reads by safety policy.",
                "Target an approved external application window.",
            ));
        }
        let Some(bundle_id) = helper_bundle else {
            return Ok(0);
        };
        if admitted_apps.is_empty() {
            return Err(not_sent(
                "app_not_approved",
                "Target application is not approved for menubar shortcut reads.",
                "Bind and approve the application before reading menubar shortcuts.",
            ));
        }
        let reply = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(
                &bundle_id,
                "menubarShortcuts",
                json!({ "pid": pid, "apps": admitted_apps }),
                Duration::from_millis(1500),
            )
            .await
            .map_err(|_| {
                not_sent(
                    "downstream_failure",
                    "Failed to query menubar shortcuts from helper.",
                    "Retry after helper reconnects.",
                )
            })?;
        let Some(cache) = MenubarShortcutCache::from_helper_json(&reply) else {
            return Ok(0);
        };
        let count = cache.len();
        let mut inner = self.inner.lock().await;
        if let Some(bound) = inner.bound.get_mut(&(thread.clone(), target_id.to_owned())) {
            bound.menubar_shortcuts = Some(cache);
        }
        Ok(count)
    }

    /// Reads structured AX text from the focused control in `pid` via the TCC-granted macOS helper.
    /// Enforces enabled, emergency-stop, session-lock, host-PID, excluded-app, and approved-app
    /// gates before issuing the helper RPC.
    pub async fn read_structured_text_via_helper(
        &self,
        pid: u32,
        bundle_id_hint: Option<&str>,
    ) -> Result<StructuredTextRead, AppError> {
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        if is_host_owned_pid(pid) {
            return Err(not_sent(
                "app_excluded",
                "GOAT's own processes are excluded from structured text reads.",
                "Target an approved external application window.",
            ));
        }
        if bundle_id_hint.is_some_and(is_excluded_application) {
            if bundle_id_hint.is_some_and(crate::cua::manifest::is_script_runner_bundle) {
                return Err(script_runner_excluded_error());
            }
            return Err(not_sent(
                "app_excluded",
                "This application is excluded from structured text reads by safety policy.",
                "Target an approved external application window.",
            ));
        }
        if self.is_secure_input_active() {
            return Err(secure_refusal());
        }
        let (helper_bundle, admitted_apps) = {
            let inner = self.inner.lock().await;
            let bundle = inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.bundle_id.clone());
            let admitted: Vec<String> = inner.admitted.iter().cloned().collect();
            (bundle, admitted)
        };
        if admitted_apps.is_empty()
            || bundle_id_hint.is_some_and(|hint| {
                let want = app_key(hint);
                !admitted_apps.iter().any(|a| app_key(a) == want)
            })
        {
            return Err(not_sent(
                "app_not_approved",
                "Target application is not approved for structured text reads.",
                "Bind and approve the application before reading structured text.",
            ));
        }
        let helper_bundle = helper_bundle.ok_or_else(|| {
            not_sent(
                "computer_use_helper_unreachable",
                "Structured AX text read requires an active macOS Computer Use helper.",
                "Ensure GOAT Computer Use helper is running and Accessibility is granted.",
            )
        })?;
        let reply = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(
                &helper_bundle,
                "readStructuredText",
                json!({ "pid": pid, "apps": admitted_apps }),
                Duration::from_secs(2),
            )
            .await
            .map_err(|_| {
                not_sent(
                    "ax_structured_text_refused",
                    "Helper refused structured AX text read.",
                    "Observe the window instead.",
                )
            })?;
        StructuredTextRead::from_helper_json(&reply).ok_or_else(|| {
            not_sent(
                "ax_structured_text_refused",
                "Helper returned an unreadable structured text payload.",
                "Observe the window instead.",
            )
        })
    }

    /// Starts a host-managed macOS `SCRecordingOutput` window recording on the active helper
    /// service. Never accepts caller file paths and fails closed in `--read-only`, lock, disable,
    /// or emergency-stop states.
    pub async fn start_native_recording(
        &self,
        req: &NativeRecordingRequest,
    ) -> Result<Value, AppError> {
        if !self.is_enabled() {
            return Err(Self::disabled_error());
        }
        if self.is_emergency_stopped() {
            return Err(Self::emergency_stopped_error());
        }
        if self.is_session_locked() {
            return Err(Self::screen_locked_error());
        }
        let params = validate_start_request(req, self.mcp_flags().read_only)
            .map_err(|e| not_sent(e.code, e.message, "Adjust the recording request and retry."))?;
        let bundle_id = {
            let inner = self.inner.lock().await;
            inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.bundle_id.clone())
        }
        .ok_or_else(|| {
            not_sent(
                "computer_use_helper_unreachable",
                "Native recording requires an active macOS Computer Use helper.",
                "Ensure GOAT Computer Use helper is running on macOS 15+.",
            )
        })?;
        let reply = crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(&bundle_id, "startRecording", params, Duration::from_secs(5))
            .await
            .map_err(|_| {
                not_sent(
                    "native_recording_failed",
                    "Helper failed to start native window recording.",
                    "Check Screen Recording permission and macOS 15+.",
                )
            })?;
        if let Some(id) = reply.get("recordingId").and_then(Value::as_str) {
            let inner = self.inner.lock().await;
            inner.active_recordings.set_active(id.to_owned());
        }
        Ok(reply)
    }

    /// Stops (and optionally discards + unlinks) an active native recording on the helper service.
    pub async fn stop_native_recording(
        &self,
        recording_id: &str,
        discard: bool,
    ) -> Result<Value, AppError> {
        let bundle_id = {
            let inner = self.inner.lock().await;
            let _ = inner.active_recordings.take_active();
            inner
                .driver
                .as_ref()
                .and_then(|d| d.helper())
                .map(|h| h.bundle_id.clone())
        }
        .ok_or_else(|| {
            not_sent(
                "computer_use_helper_unreachable",
                "No active macOS Computer Use helper is running.",
                "Start Computer Use first.",
            )
        })?;
        crate::cua::helper::HelperServiceManager::global()
            .call_active_service_rpc(
                &bundle_id,
                "stopRecording",
                json!({ "recordingId": recording_id, "discard": discard }),
                Duration::from_secs(5),
            )
            .await
            .map_err(|_| {
                not_sent(
                    "native_recording_failed",
                    "Helper failed to stop native window recording.",
                    "Check recording status.",
                )
            })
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
