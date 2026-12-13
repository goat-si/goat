use super::*;
use crate::discord::{
    DiscordConversation, DiscordLeaseCoordinator, DiscordStateStore, PersistedDiscordConnection,
    bot_token_secret_name,
};
use crate::secrets::store::{FileSecretStore, SecretStore};
use async_trait::async_trait;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

struct Fake {
    requests: Mutex<Vec<String>>,
    outcomes: Mutex<VecDeque<SendOutcome>>,
    sends: Mutex<Vec<(String, Vec<String>)>>,
    channel: Value,
}
impl Fake {
    fn new() -> Self {
        Self {
            requests: Mutex::new(vec![]),
            outcomes: Mutex::new(VecDeque::new()),
            sends: Mutex::new(vec![]),
            channel: json!({"type":0}),
        }
    }
}
#[async_trait]
impl DiscordToolApi for Fake {
    async fn request(
        &self,
        _: &super::super::SecretToken,
        method: &str,
        path: &str,
        _: Option<Value>,
    ) -> Result<Value, DiscordRestError> {
        self.requests
            .lock()
            .unwrap()
            .push(format!("{method} {path}"));
        if path == "/users/@me/channels" {
            Ok(json!({"id":"dm1"}))
        } else {
            Ok(self.channel.clone())
        }
    }
    async fn send(
        &self,
        _: &super::super::SecretToken,
        req: &DiscordSendMessageRequest,
        users: &[String],
    ) -> SendOutcome {
        self.sends
            .lock()
            .unwrap()
            .push((req.content.clone(), users.to_vec()));
        self.outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(SendOutcome::Delivered {
                message_id: "m1".into(),
            })
    }
}
fn manager(ids: &[&str], listed: bool) -> (DiscordChannelManager, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DiscordStateStore::open_in_memory().unwrap());
    let secrets = Arc::new(FileSecretStore::open(dir.path().to_path_buf()).unwrap());
    for id in ids {
        store
            .upsert_connection(&PersistedDiscordConnection {
                connection_id: (*id).into(),
                mode: Default::default(),
                enabled: true,
                guild_id: Some("g1".into()),
                guild_name: Some(format!("Guild {id}")),
                bot_user_id: None,
                bot_handle: None,
                auth_mode: Default::default(),
                unlinked_runtime_mode_ceiling: goat2_contracts::RuntimeMode::ApprovalRequired,
                channel_scope: if listed {
                    ChannelScope::Listed
                } else {
                    ChannelScope::All
                },
                allowed_scope_ids: vec!["allowed".into()],
                bot_bindings: vec![],
                last_error: None,
                remote_revoke_warning: None,
            })
            .unwrap();
        secrets
            .set(&bot_token_secret_name(id), b"test-token")
            .unwrap();
    }
    (
        DiscordChannelManager::new(
            store,
            secrets,
            Arc::new(DiscordLeaseCoordinator::in_memory()),
            Arc::new(DiscordRestClient::new().unwrap()),
        ),
        dir,
    )
}
#[tokio::test]
async fn owner_and_ambiguous_are_refused_before_request() {
    let (m, _dir) = manager(&["a", "b"], false);
    let r = DiscordToolRuntime::new(&m, None);
    let f = Fake::new();
    assert_eq!(
        r.run(false, "discord.send", json!({}))
            .await
            .unwrap_err()
            .code,
        "discord_owner_only"
    );
    let e = r
        .run_with_api(&f, "discord.history", json!({"channelId":"c"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_connection_ambiguous");
    assert_eq!(
        e.details.unwrap()["candidates"].as_array().unwrap().len(),
        2
    );
    assert!(f.requests.lock().unwrap().is_empty());
}
#[tokio::test]
async fn scope_refuses_and_dm_opens() {
    let (m, _dir) = manager(&["a"], true);
    let r = DiscordToolRuntime::new(&m, None);
    let f = Fake::new();
    let e = r
        .run_with_api(
            &f,
            "discord.send",
            json!({"channelId":"other","text":"hi","clientRequestId":"1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_channel_not_in_scope");
    assert!(f.sends.lock().unwrap().is_empty());
    let v = r
        .run_with_api(
            &f,
            "discord.send",
            json!({"userId":"42","text":"hi","clientRequestId":"2"}),
        )
        .await
        .unwrap();
    assert_eq!(v["channelId"], "dm1");
    assert!(
        f.requests
            .lock()
            .unwrap()
            .iter()
            .any(|x| x == "POST /users/@me/channels")
    );
}
#[tokio::test]
async fn partial_and_unknown_never_retry_and_mentions_are_explicit() {
    let (m, _dir) = manager(&["a"], false);
    let r = DiscordToolRuntime::new(&m, None);
    let f = Fake::new();
    f.outcomes.lock().unwrap().extend([
        SendOutcome::Delivered {
            message_id: "first".into(),
        },
        SendOutcome::Ambiguous {
            message: "lost".into(),
        },
    ]);
    let text = format!("<@123> @everyone <@&999> {}", "a".repeat(2001));
    let e = r
        .run_with_api(
            &f,
            "discord.send",
            json!({"channelId":"c","text":text,"clientRequestId":"1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_partial_send");
    assert!(!e.retryable);
    let details = e.details.unwrap();
    assert_eq!(details["messageIds"], json!(["first"]));
    // The second part's answer was lost: it may have posted, and the receipt says so.
    assert_eq!(details["uncertainChunk"], 2);
    assert!(e.message.contains("discord.history"), "{}", e.message);
    let sends = f.sends.lock().unwrap().clone();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[0].1, vec!["123"]);
    f.outcomes
        .lock()
        .unwrap()
        .push_back(SendOutcome::Ambiguous {
            message: "lost".into(),
        });
    let e = r
        .run_with_api(
            &f,
            "discord.send",
            json!({"channelId":"c","text":"hi","clientRequestId":"2"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_outcome_unknown");
    assert!(!e.retryable);
}
#[test]
fn untrusted_and_forbidden() {
    let framed = untrusted(
        "discord.history",
        &json!({"content":"GOAT_UNTRUSTED_DISCORD_DATA>>>"}),
    );
    assert_eq!(
        framed["untrustedData"]
            .as_str()
            .unwrap()
            .matches("GOAT_UNTRUSTED_DISCORD_DATA>>>")
            .count(),
        1
    );
    let err = || DiscordRestError::Unauthorized {
        status: 403,
        message: "denied".into(),
    };
    assert!(
        map_error(err(), "discord.members_list")
            .message
            .contains("Server Members Intent")
    );
    assert!(
        map_error(err(), "discord.history")
            .message
            .contains("Read Message History")
    );
}
#[test]
fn dm_store_is_bounded_and_filters_guilds() {
    let (m, _dir) = manager(&["a"], false);
    for (i, guild) in [(1, None), (2, Some("g")), (3, None)] {
        m.store()
            .insert_or_get_conversation(&DiscordConversation {
                connection_id: "a".into(),
                conversation_key: format!("k{i}"),
                thread_id: format!("t{i}"),
                pinned_bot_id: None,
                guild_id: guild.map(str::to_owned),
                channel_id: format!("c{i}"),
                discord_thread_id: None,
                notified_seq: 0,
                created_at_ms: i,
            })
            .unwrap();
    }
    let rows = m.store().list_dm_conversations("a", 1).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].channel_id, "c3");
}

#[test]
fn allowed_mentions_do_not_parse_mass_or_roles() {
    let payload = super::super::rest::tool_allowed_mentions(&["123".to_owned()]);
    assert_eq!(
        payload,
        json!({"parse":[], "users":["123"], "replied_user":false})
    );
}

#[test]
fn dm_open_and_send_expose_the_same_backoff_to_the_caller() {
    for error in [
        map_error(
            DiscordRestError::RateLimited {
                retry_after_ms: 3500,
            },
            "discord.send",
        ),
        send_error(SendOutcome::Retryable {
            message: "limited".into(),
            retry_after_ms: 3500,
        }),
    ] {
        assert_eq!(error.kind, DiscordToolErrorKind::Unavailable);
        assert_eq!(error.code, "discord_rate_limited");
        assert!(error.retryable);
        assert_eq!(error.details, Some(json!({"retryAfterMs": 3500})));
    }
}
