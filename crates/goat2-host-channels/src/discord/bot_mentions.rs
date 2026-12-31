use std::{collections::BTreeMap, sync::Mutex};

use super::manager::DiscordChannelManager;

/// Local-only subset of Discord's unlinked conversations.
pub const AUTOMATION_THREAD_PREFIX: &str = "thr_discord_unlinked_automation_";

#[derive(Default)]
pub(super) struct Policy(BTreeMap<(String, String), Channel>);

#[derive(Default)]
struct Channel {
    sequence: u64,
    pending: bool,
    last_bot: Option<(u64, u64)>,
    last_human: u64,
    senders: BTreeMap<String, Option<u64>>,
}

impl Policy {
    pub(super) fn from_config(config: &str) -> Self {
        let mut policy = Self::default();
        for entry in config.split(',') {
            let fields: Vec<_> = entry.trim().split(':').collect();
            let [connection, channel, sender] = fields.as_slice() else {
                continue;
            };
            if connection.is_empty()
                || ![channel, sender].iter().all(|id| {
                    id.bytes().all(|b| b.is_ascii_digit()) && id.parse::<u64>().is_ok_and(|n| n > 0)
                })
            {
                continue;
            }
            policy
                .0
                .entry((connection.to_string(), channel.to_string()))
                .or_default()
                .senders
                .insert(sender.to_string(), None);
        }
        policy
    }
}

impl DiscordChannelManager {
    pub(super) fn forget_mentions(&self, connection: &str) {
        self.bot_mentions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .0
            .retain(|(id, _), _| id != connection);
    }

    #[cfg(test)]
    pub(crate) fn configure_test_mentions(&self, config: &str) {
        *self.bot_mentions.lock().unwrap() = Policy::from_config(config);
    }
}

pub(crate) struct Reservation<'a> {
    policy: &'a Mutex<Policy>,
    key: (String, String),
    sender: Option<String>,
    sequence: u64,
    now: u64,
}

impl<'a> Reservation<'a> {
    pub(super) fn reserve(
        policy: &'a Mutex<Policy>,
        connection: &str,
        channel: &str,
        bot: Option<&str>,
        retry: bool,
        now: u64,
    ) -> Result<Option<Self>, ()> {
        let key = (connection.to_owned(), channel.to_owned());
        let mut locked = policy.lock().map_err(|_| ())?;
        let Some(state) = locked.0.get_mut(&key) else {
            return bot.is_none().then_some(None).ok_or(());
        };
        let sequence = state.sequence.checked_add(1).ok_or(())?;
        if let Some(sender) = bot {
            let last = state.senders.get(sender).ok_or(())?;
            if retry {
                return Ok(None);
            }
            if state.pending
                || state.last_bot.is_some_and(|(seq, t)| {
                    seq >= state.last_human || now.saturating_sub(t) < 30_000
                })
                || last.is_some_and(|t| now.saturating_sub(t) < 60_000)
            {
                return Err(());
            }
            state.pending = true;
        }
        state.sequence = sequence;
        Ok(Some(Self {
            policy,
            key,
            sender: bot.map(str::to_owned),
            sequence,
            now,
        }))
    }

    pub(crate) fn commit(mut self) {
        let mut locked = self.policy.lock().unwrap_or_else(|e| e.into_inner());
        let Some(state) = locked.0.get_mut(&self.key) else {
            return;
        };
        // Order by admission, even when an older human delivery finishes after a bot.
        if let Some(sender) = self.sender.take() {
            state.pending = false;
            state.last_bot = Some((self.sequence, self.now));
            state.senders.insert(sender, Some(self.now));
        } else {
            state.last_human = state.last_human.max(self.sequence);
        }
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        if self.sender.is_some()
            && let Some(state) = self
                .policy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .0
                .get_mut(&self.key)
        {
            state.pending = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_scoped_gateway_question_can_use_the_connection_policy() {
        use crate::discord::{manager_tests::*, tests::spawn_axum, *};
        use goat2_contracts::{BotId, ChannelBotBinding, ChannelScope, RuntimeMode};
        use serde_json::json;
        let app = axum::Router::new().route(
            "/users/@me",
            axum::routing::get(|| async { axum::Json(json!({"id":"9001", "username":"goat"})) }),
        );
        let dir = tempfile::tempdir().unwrap();
        let mgr = make_manager(&spawn_axum(app).await, &dir);
        mgr.configure_byob(DiscordConfigureByobRequest {
            connection_id: "c".into(),
            enabled: true,
            bot_token: Some("valid-token".into()),
            guild_id: Some("guild-1".into()),
            channel_scope: Some(ChannelScope::Listed),
            allowed_scope_ids: Some(vec!["99".into()]),
            ..Default::default()
        })
        .await
        .unwrap();
        let lease = mgr.leases().acquire("c", "mac-host-1", 1000).unwrap();
        let frame = json!({"op":0,"t":"MESSAGE_CREATE","d":{"type":0,"id":"51","guild_id":"guild-1",
            "channel_id":"11","thread":{"id":"99"},"author":{"id":"22","bot":true},
            "mentions":[{"id":"9001"}],"content":"<@9001> help"}});
        let GatewayFrame::Dispatch { event, .. } = parse_gateway_frame(&frame.to_string()).unwrap()
        else {
            panic!()
        };
        let GatewayDispatch::BotMention(proof) = *event else {
            panic!()
        };
        let mut msg = sample_event("c", lease.lease_seq, "51", "22");
        msg.channel_id = "11".into();
        msg.author_is_bot = true;
        msg.text = proof.message().content.clone();
        mgr.configure_test_mentions("c:11:22");
        let own = DiscordIngestOutcome::OwnMessage;
        assert_eq!(mgr.admit_event(msg.clone(), None, 1001).unwrap(), own);
        assert_eq!(mgr.ingest_event(msg.clone(), None, 1001).unwrap(), own);
        let admit = || {
            mgr.admit_delivery(msg.clone(), 1002, Some(&proof), None)
                .unwrap()
        };
        assert!(matches!(
            admit().0,
            DiscordIngestOutcome::Denied {
                reason: DiscordAuthDenyReason::ChannelNotAllowed { .. }
            }
        ));
        mgr.update_routing(DiscordUpdateRoutingRequest {
            connection_id: "c".into(),
            allowed_scope_ids: Some(vec!["11".into()]),
            bot_bindings: Some(vec![ChannelBotBinding {
                scope_id: "11".into(),
                bot_id: BotId::new("channel-bot"),
                label: None,
            }]),
            ..Default::default()
        })
        .unwrap();
        mgr.configure_test_mentions("");
        assert_eq!(admit().0, own);
        mgr.configure_test_mentions("c:11:22");
        let (DiscordIngestOutcome::Accepted(input), Some(turn)) = admit() else {
            panic!()
        };
        assert_eq!(input.goat_account_id, None);
        assert_eq!(input.target_bot_id, Some(BotId::new("channel-bot")));
        assert_eq!(input.effective_runtime_mode, RuntimeMode::ApprovalRequired);
        turn.commit();
        use goat2_contracts::ChannelConnectionStatus::Reconnecting;
        mgr.record_runtime_status("c", Reconnecting, None).unwrap();
        assert_eq!(admit().0, own);
        let allowed =
            || Reservation::reserve(&mgr.bot_mentions, "c", "11", Some("22"), true, 1003).is_ok();
        assert!(allowed());
        mgr.disconnect("c", "mac-host-1", Some(lease.lease_seq), 1004)
            .unwrap();
        assert!(!allowed());
        mgr.configure_test_mentions("c:11:22");
        mgr.remove_connection_with_unbinder("c", None)
            .await
            .unwrap();
        assert!(!allowed());
    }

    #[test]
    fn ordered_reservations_bound_cycles_and_release_only_unaccepted_turns() {
        let p = Mutex::new(Policy::from_config("c:1:2,c:1:3"));
        let bot = |c, ch, id, now| Reservation::reserve(&p, c, ch, Some(id), false, now);
        let human = || {
            Reservation::reserve(&p, "c", "1", None, false, 1)
                .unwrap()
                .unwrap()
        };
        assert!(Reservation::reserve(&Mutex::default(), "c", "1", Some("2"), false, 0).is_err());
        assert!(bot("d", "1", "2", 0).is_err());
        assert!(bot("c", "4", "2", 0).is_err());
        assert!(bot("c", "1", "4", 0).is_err());
        let before = human();
        let pending = bot("c", "1", "2", 1).unwrap().unwrap();
        assert!(bot("c", "1", "3", 90_000).is_err());
        drop(pending);
        bot("c", "1", "2", 2).unwrap().unwrap().commit();
        before.commit();
        assert!(bot("c", "1", "3", 90_000).is_err());
        human().commit();
        assert!(bot("c", "1", "3", 30_001).is_err());
        assert!(bot("c", "1", "2", 30_002).is_err());
        let next = bot("c", "1", "3", 30_002).unwrap().unwrap();
        human().commit();
        next.commit();
        bot("c", "1", "2", 60_002).unwrap().unwrap().commit();
        assert!(bot("c", "1", "3", u64::MAX).is_err());
        human().commit();
        bot("c", "1", "3", u64::MAX - 1).unwrap().unwrap().commit();
        human().commit();
        assert!(bot("c", "1", "3", u64::MAX).is_err());
    }
}
