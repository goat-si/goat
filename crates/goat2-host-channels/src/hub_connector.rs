//! A moved conversation keeps its platform lease, delivery cursor and chunk
//! ledger here. The Hub can neither create a route nor supply a reply address.
use super::*;
use crate::slack::conversations::SlackConversationStore;
use crate::slack_agent::ReplyLine;

const OFFLINE: &str = "Channel connector offline or conversation changed";

#[async_trait]
pub trait HubConnector: Send + Sync {
    /// None means the original local bot still owns this conversation. An
    /// error must reach the platform without falling back to local admission.
    async fn inbound(&self, msg: &UnifiedInboundMessage) -> Result<Option<ThreadId>, String>;
}

impl RuntimeDeps {
    pub(super) async fn route(
        &self,
        msg: &UnifiedInboundMessage,
    ) -> Result<Option<ThreadId>, String> {
        let state = self.supervisor_state.upgrade().ok_or(OFFLINE)?;
        let bridge = state.lock().map_err(|_| OFFLINE)?.connector.clone();
        match bridge {
            Some(bridge) => bridge.inbound(msg).await,
            None => Ok(None),
        }
    }

    pub(super) async fn deliver(
        &self,
        sink: &dyn UnifiedChannelInboundSink,
        msg: UnifiedInboundMessage,
    ) -> Result<ThreadId, String> {
        match self.route(&msg).await? {
            Some(id) => Ok(id),
            None => sink.deliver_inbound(msg).await,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct ChannelRoute {
    pub connection: String,
    pub conversation: String,
    pub slack_address: Option<ReplyAddress>,
    pub notified_seq: u64,
}

impl UnifiedChannelSupervisor {
    pub fn set_hub_connector(&self, connector: Arc<dyn HubConnector>) {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .connector = Some(connector);
    }

    pub async fn route_inbound(
        &self,
        msg: &UnifiedInboundMessage,
    ) -> Result<Option<ThreadId>, String> {
        self.deps.route(msg).await
    }

    fn slack_conversations(&self) -> Result<SlackConversationStore, String> {
        let path = self.deps.data_dir.join("channels/slack/state.sqlite");
        if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(OFFLINE.into());
        }
        SlackConversationStore::open(path).map_err(|_| OFFLINE.into())
    }

    pub fn channel_route(&self, tid: &ThreadId) -> Result<ChannelRoute, String> {
        let id = tid.as_str();
        let d = &self.deps;
        if id.starts_with(goat2_contracts::DISCORD_CONVERSATION_THREAD_PREFIX) {
            let c = d
                .discord
                .store()
                .get_conversation_by_thread(id)
                .map_err(|_| OFFLINE)?
                .ok_or(OFFLINE)?;
            if d.discord
                .get_connection(&c.connection_id)
                .map_err(|_| OFFLINE)?
                .is_none_or(|(c, _)| !c.enabled)
            {
                return Err(OFFLINE.into());
            }
            return Ok(ChannelRoute {
                connection: c.connection_id,
                conversation: c.conversation_key,
                slack_address: None,
                notified_seq: c.notified_seq,
            });
        }
        if id.starts_with(goat2_contracts::TELEGRAM_CONVERSATION_THREAD_PREFIX) {
            let c = d
                .telegram
                .store()
                .get_conversation_by_thread(id)
                .map_err(|_| OFFLINE)?
                .ok_or(OFFLINE)?;
            if d.telegram
                .get_connection(&c.connection_id)
                .map_err(|_| OFFLINE)?
                .is_none_or(|(c, _)| !c.enabled)
            {
                return Err(OFFLINE.into());
            }
            return Ok(ChannelRoute {
                connection: c.connection_id,
                conversation: c.conversation_key,
                slack_address: None,
                notified_seq: c.notified_seq,
            });
        }
        if !id.starts_with(goat2_contracts::SLACK_CONVERSATION_THREAD_PREFIX) {
            return Err(OFFLINE.into());
        }
        let route = if let Some(c) = d.managed_slack_convs.get(id) {
            ChannelRoute {
                connection: c.connection_id,
                conversation: id.to_owned(),
                slack_address: Some(c.reply_address),
                notified_seq: c.notified_seq,
            }
        } else {
            let c = self
                .slack_conversations()?
                .by_thread(id)
                .map_err(|_| OFFLINE)?
                .ok_or(OFFLINE)?;
            ChannelRoute {
                connection: c.connection_id,
                conversation: c.conversation_key,
                slack_address: Some(c.reply_address),
                notified_seq: c.notified_seq,
            }
        };
        if d.slack
            .get_connection(&route.connection, now_ms())
            .map_err(|_| OFFLINE)?
            .is_none_or(|c| !c.enabled)
        {
            return Err(OFFLINE.into());
        }
        Ok(route)
    }

    /// Queue through the same fenced ledgers as a local read. A failure
    /// before the cursor advances leaves exactly the same chunk keys on retry.
    pub async fn queue_hub_reply(
        &self,
        id: &ThreadId,
        route: &ChannelRoute,
        seq: u64,
        line: &ReplyLine,
        slack_holder: Option<&str>,
    ) -> Result<(), String> {
        let text = &line.text;
        if seq <= route.notified_seq
            || seq > i64::MAX as u64
            || text.trim().is_empty()
            || self.channel_route(id)? != *route
        {
            return Err(OFFLINE.into());
        }
        let d = &self.deps;
        if route.slack_address.is_some() && d.managed_slack_convs.get(id.as_str()).is_none() {
            let db = self.slack_conversations()?;
            let c = db
                .by_thread(id.as_str())
                .map_err(|_| OFFLINE)?
                .ok_or(OFFLINE)?;
            if c.connection_id != route.connection
                || c.conversation_key != route.conversation
                || Some(&c.reply_address) != route.slack_address.as_ref()
                || c.notified_seq != route.notified_seq
            {
                return Err(OFFLINE.into());
            }
            let now = now_ms();
            let lease = d
                .slack
                .leases()
                .state(&route.connection, now)
                .map_err(|_| OFFLINE)?
                .filter(|l| l.active)
                .ok_or(OFFLINE)?;
            let holder = slack_holder
                .filter(|h| lease.holder_machine_id.as_deref() == Some(*h))
                .ok_or(OFFLINE)?;
            return crate::slack_oauth::enqueue(
                &d.slack,
                &db,
                holder,
                &c,
                lease.lease_seq,
                &[(seq, line.clone())],
                seq,
                now,
            )
            .map_err(|_| OFFLINE.into());
        }
        unified_outbox::dispatch_outbound_for_thread(
            d,
            unified_outbox::Replies::Hub(route, seq, text),
            id,
        )
        .await;
        if self.channel_route(id)?.notified_seq < seq {
            return Err(OFFLINE.into());
        }
        Ok(())
    }
}
