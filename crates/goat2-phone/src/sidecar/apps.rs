//! Read-only `list_apps` and `resolve_app` requests.

use serde_json::json;

use super::{SidecarTransport, uds::map_observe_uds_error};
use crate::app_catalog::{AppCatalog, InstalledApp, parse_app, parse_app_list};
use crate::protocol::PhoneError;

impl SidecarTransport {
    /// Every app the phone reports. Filtering stays on the host: the request's filter shape is not
    /// part of the published protocol.
    pub(crate) async fn list_apps(&self, device_id: &str) -> Result<AppCatalog, PhoneError> {
        let resp = self
            .call_raw("list_apps", json!({ "deviceId": device_id }))
            .await?;
        if !resp.ok {
            return Err(map_observe_uds_error(resp.error));
        }
        resp.result
            .as_ref()
            .and_then(parse_app_list)
            .ok_or_else(|| PhoneError::Transport("invalid list_apps response".to_owned()))
    }

    /// The app the sidecar itself picks for `name`; `None` when it finds none or several.
    pub(crate) async fn resolve_app(
        &self,
        device_id: &str,
        name: &str,
    ) -> Result<Option<InstalledApp>, PhoneError> {
        let resp = self
            .call_raw(
                "resolve_app",
                json!({ "deviceId": device_id, "name": name }),
            )
            .await?;
        if resp.ok {
            return Ok(resp
                .result
                .as_ref()
                .and_then(|r| r.get("app"))
                .and_then(parse_app));
        }
        match resp.error {
            Some(err) if matches!(err.code.as_str(), "app_not_found" | "ambiguous_app") => Ok(None),
            err => Err(map_observe_uds_error(err)),
        }
    }
}
