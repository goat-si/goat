//! The interactive `observe` request and its optional fields.

use serde_json::Value;

use super::{SidecarTransport, observe_request_timeout, target_params, uds::map_observe_uds_error};
use crate::protocol::{CommandReceipt, CommandTarget, PhoneError};

/// What one interactive observation asks for. A field left at its default is not sent, and a sidecar
/// that does not know a field ignores it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ObserveOptions {
    pub include_image: bool,
    /// Draw numbered marks for the elements on the screenshot.
    pub annotate: bool,
    /// Snapshot the caller already holds: the sidecar may answer `unchanged` instead of a new tree.
    pub if_changed_since: Option<String>,
}

impl SidecarTransport {
    pub async fn observe_with_image(
        &self,
        target: &CommandTarget,
        include_image: bool,
    ) -> Result<CommandReceipt, PhoneError> {
        let options = ObserveOptions {
            include_image,
            ..ObserveOptions::default()
        };
        self.observe_with_options(target, &options).await
    }

    pub async fn observe_with_options(
        &self,
        target: &CommandTarget,
        options: &ObserveOptions,
    ) -> Result<CommandReceipt, PhoneError> {
        let mut params = target_params(target);
        if let Some(map) = params.as_object_mut() {
            if options.include_image {
                map.insert("includeImage".to_owned(), Value::Bool(true));
                map.insert("includeScreenshot".to_owned(), Value::Bool(true));
            }
            if options.annotate {
                map.insert("annotate".to_owned(), Value::Bool(true));
            }
            if let Some(base) = &options.if_changed_since {
                map.insert("ifChangedSince".to_owned(), Value::String(base.clone()));
            }
        }
        let timeout = observe_request_timeout(self.config.request_timeout);
        let (resp, _) = self
            .call_raw_bound_with_timeout("observe", params, None, timeout)
            .await?;
        if !resp.ok {
            return Err(map_observe_uds_error(resp.error));
        }
        serde_json::from_value(resp.result.unwrap_or(Value::Null))
            .map_err(|e| PhoneError::Transport(format!("invalid observe receipt: {e}")))
    }
}
