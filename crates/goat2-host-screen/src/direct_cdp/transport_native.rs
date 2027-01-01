//! Chrome MV3 Native Messaging implementation of [`CdpTransport`] split from `transport.rs`.

use super::{CdpError, CdpTarget, CdpTransport, redact_accessibility_answer};
use crate::chrome_bridge::broker::{ChromeBridgeBrokerHandle, ChromeBridgeError};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::time::Instant;

/// Chrome MV3 Native Messaging implementation of [`CdpTransport`] backed by
/// [`ChromeBridgeBrokerHandle`].
pub struct NativeMessagingCdpTransport {
    broker: ChromeBridgeBrokerHandle,
    profile_key: String,
    closed: AtomicBool,
}

impl NativeMessagingCdpTransport {
    pub fn new(broker: ChromeBridgeBrokerHandle, profile_key: impl Into<String>) -> Self {
        Self {
            broker,
            profile_key: profile_key.into(),
            closed: AtomicBool::new(false),
        }
    }

    pub fn profile_key(&self) -> &str {
        &self.profile_key
    }
}

#[async_trait]
impl CdpTransport for NativeMessagingCdpTransport {
    async fn call(
        &self,
        target: &CdpTarget,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, CdpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(CdpError::Closed);
        }
        let Some(tab_id) = target.external_tab_id else {
            return Err(CdpError::Protocol {
                code: -32602,
                message: "Chrome MV3 transport requires external_tab_id".to_owned(),
            });
        };
        self.broker
            .send_cdp_call(
                &self.profile_key,
                tab_id,
                target.session_id.as_deref(),
                method,
                params,
                deadline,
            )
            .await
            .map_err(|err| match err {
                ChromeBridgeError::Timeout => CdpError::Timeout,
                ChromeBridgeError::Disconnected
                | ChromeBridgeError::ExtensionNotConnected
                | ChromeBridgeError::ProfileNotFound(_) => CdpError::Closed,
                ChromeBridgeError::Remote {
                    code,
                    cdp_code,
                    message,
                    ..
                } => CdpError::Protocol {
                    code: cdp_code.unwrap_or(-32000),
                    message: format!("{code}: {message}"),
                },
                ChromeBridgeError::ProfileSelectionRequired { .. }
                | ChromeBridgeError::Framing(_)
                | ChromeBridgeError::Startup(_) => CdpError::Protocol {
                    code: -32000,
                    message: err.to_string(),
                },
            })
            .map(|value| redact_accessibility_answer(method, value))
    }

    fn is_closed(&self) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return true;
        }
        !self
            .broker
            .connected_profiles()
            .iter()
            .any(|p| p.profile_key == self.profile_key)
    }

    async fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }

    fn says_when_queued(&self) -> bool {
        true
    }
}
