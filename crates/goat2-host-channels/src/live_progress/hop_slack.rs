//! How a Slack call leaves this host: through the Socket Mode runtime of a personal bot, or with the workspace token a
//! one-click install stored here. Both answer the same `slack/*` methods, so nothing else in live progress differs.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::slack::tools::SlackToolIo;
use crate::slack_bridge::{REQUEST_TIMEOUT, TransportSlot};
use crate::slack_transport::SlackTransportError;

/// The way to one connection's Slack and the lease it is held under. None while this host does not hold it.
type Open = Arc<dyn Fn(&str) -> Option<(Arc<dyn SlackToolIo>, u64)> + Send + Sync>;

#[derive(Clone)]
pub struct SlackHop {
    open: Open,
    answers_here: bool,
}

impl SlackHop {
    /// A personal bot: Socket Mode, under the lease of its running bridge.
    pub fn personal(
        slot: Arc<TransportSlot>,
        lease: impl Fn(&str) -> Option<u64> + Send + Sync + 'static,
    ) -> Self {
        Self {
            open: Arc::new(move |connection| Some((slot.clone() as _, lease(connection)?))),
            answers_here: true,
        }
    }

    /// One-click: the Web API with the stored workspace token.
    pub(crate) fn one_click(
        open: impl Fn(&str) -> Option<(Arc<dyn SlackToolIo>, u64)> + Send + Sync + 'static,
    ) -> Self {
        Self {
            open: Arc::new(open),
            answers_here: false,
        }
    }

    /// Requests get a card with buttons in Slack: only the personal-bot runtime posts them.
    pub(crate) fn answers_here(&self) -> bool {
        self.answers_here
    }

    pub(crate) async fn call(
        &self,
        connection: &str,
        method: &str,
        mut params: Value,
    ) -> Result<Value, SlackTransportError> {
        let (io, lease) = (self.open)(connection).ok_or_else(|| {
            SlackTransportError::NotSent("this host does not hold the Slack connection".into())
        })?;
        params["connectionId"] = json!(connection);
        params["leaseSeq"] = json!(lease);
        io.request(method, params, REQUEST_TIMEOUT).await
    }
}
