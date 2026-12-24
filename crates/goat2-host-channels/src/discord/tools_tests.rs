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
            channel: json!({"type":0,"guild_id":"11"}),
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
        if path == "/channels/20/messages/31/threads" {
            return Ok(json!({"id":"31"}));
        }
        if path == "/users/@me/channels" {
            Ok(json!({"id":"51"}))
        } else {
            let mut v = self.channel.clone();
            if path == "/users/@me/guilds?limit=200" {
                return Ok(json!([{"id":"11","name":"one"},{"id":"12","name":"two"}]));
            }
            if path == "/guilds/11/members/42" {
                return Ok(json!({"user":{"id":"42","username":"test"}}));
            }
            if path.ends_with("/messages?limit=50") {
                return Ok(json!([]));
            }
            if let Some(id) = path.strip_prefix("/channels/")
                && v.get("id").is_none()
            {
                v["id"] = json!(id);
            }
            Ok(v)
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
                message_id: "61".into(),
            })
    }
}
pub(super) fn manager(ids: &[&str], listed: bool) -> (DiscordChannelManager, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(DiscordStateStore::open_in_memory().unwrap());
    let secrets = Arc::new(FileSecretStore::open(dir.path().to_path_buf()).unwrap());
    for id in ids {
        store
            .upsert_connection(&PersistedDiscordConnection {
                connection_id: (*id).into(),
                mode: Default::default(),
                enabled: true,
                guild_id: Some("11".into()),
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
                allowed_scope_ids: vec!["20".into()],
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
        .run_with_api(&f, "discord.history", json!({"channelId":"20"}))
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
            json!({"channelId":"21","text":"hi","clientRequestId":"1"}),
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
    assert_eq!(v["channelId"], "51");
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
            message_id: "62".into(),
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
            json!({"channelId":"20","text":text,"clientRequestId":"1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_partial_send");
    assert!(!e.retryable);
    let details = e.details.unwrap();
    assert_eq!(details["messageIds"], json!(["62"]));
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
            json!({"channelId":"20","text":"hi","clientRequestId":"2"}),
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

#[tokio::test]
async fn channel_tools_never_accept_another_guild_for_a_pinned_connection() {
    let (m, _dir) = manager(&["a"], false);
    let f = Fake::new();
    let r = DiscordToolRuntime::new(&m, None);
    assert!(
        r.run_with_api(
            &f,
            "discord.channels_list",
            json!({"connectionId":"a","guildId":"123456789012345678"})
        )
        .await
        .is_err()
    );
    assert!(f.requests.lock().unwrap().is_empty());
}

#[tokio::test]
async fn every_channel_tool_checks_guild_before_read_or_mutation() {
    let (m, _dir) = manager(&["a"], false);
    let mut f = Fake::new();
    f.channel = json!({"id":"21","type":0,"guild_id":"999"});
    let r = DiscordToolRuntime::new(&m, None);
    for (path, args) in [
        ("discord.history", json!({"channelId":"21"})),
        ("discord.thread_read", json!({"threadId":"21"})),
        ("discord.channel_info", json!({"channelId":"21"})),
        (
            "discord.send",
            json!({"channelId":"21","text":"hi","clientRequestId":"k"}),
        ),
        (
            "discord.reply",
            json!({"channelId":"21","text":"hi","replyToMessageId":"31","clientRequestId":"k"}),
        ),
        (
            "discord.react",
            json!({"channelId":"21","messageId":"31","emoji":"✅","clientRequestId":"k"}),
        ),
        (
            "discord.upload",
            json!({"channelId":"21","path":"missing","clientRequestId":"k"}),
        ),
        (
            "discord.thread_create",
            json!({"channelId":"21","messageId":"31","name":"topic","clientRequestId":"k"}),
        ),
    ] {
        assert_eq!(
            r.run_with_api(&f, path, args).await.unwrap_err().kind,
            DiscordToolErrorKind::Refused,
            "{path}"
        );
        assert_eq!(
            std::mem::take(&mut *f.requests.lock().unwrap()),
            ["GET /channels/21"]
        );
    }
    assert!(f.sends.lock().unwrap().is_empty());
}

pub(super) fn configure(
    m: &DiscordChannelManager,
    mode: ChannelConnectionMode,
    guild: Option<&str>,
) {
    let mut row = m.store().get_connection("a").unwrap().unwrap();
    row.guild_id = guild.map(str::to_owned);
    row.mode = mode;
    m.store().upsert_connection(&row).unwrap();
}

#[tokio::test]
async fn byob_unpinned_requires_membership_and_never_uses_global_users() {
    let (m, _dir) = manager(&["a"], false);
    configure(&m, ChannelConnectionMode::Byob, None);
    let f = Fake::new();
    let r = DiscordToolRuntime::new(&m, None);
    let list = r
        .run_with_api(&f, "discord.guilds_list", json!({}))
        .await
        .unwrap();
    assert!(list["untrustedData"].as_str().unwrap().contains("two"));
    for args in [
        json!({"guildId":"99","userId":"42"}),
        json!({"userId":"42"}),
    ] {
        assert!(
            r.run_with_api(&f, "discord.user_lookup", args)
                .await
                .is_err()
        );
    }
    let user = r
        .run_with_api(
            &f,
            "discord.user_lookup",
            json!({"guildId":"11","userId":"42"}),
        )
        .await
        .unwrap();
    assert!(user["untrustedData"].as_str().unwrap().contains("<@42>"));
    let calls = f.requests.lock().unwrap();
    assert_eq!(calls.last().unwrap(), "GET /guilds/11/members/42");
    assert!(
        calls
            .iter()
            .all(|x| x == "GET /users/@me/guilds?limit=200" || x == "GET /guilds/11/members/42")
    );
}

#[tokio::test]
async fn byob_dm_requires_known_channel_or_verified_guild_member() {
    let (m, _dir) = manager(&["a"], true);
    let r = DiscordToolRuntime::new(&m, None);
    let mut f = Fake::new();
    f.channel = json!({"type":1});
    let args = json!({"channelId":"55"});
    assert!(
        r.run_with_api(&f, "discord.history", args.clone())
            .await
            .is_err()
    );
    assert!(
        r.run_with_api(
            &f,
            "discord.send",
            json!({"userId":"999","text":"hello","clientRequestId":"k"})
        )
        .await
        .is_err()
    );
    assert_eq!(
        *f.requests.lock().unwrap(),
        ["GET /channels/55", "GET /guilds/11/members/999"]
    );
    m.store()
        .insert_or_get_conversation(&DiscordConversation {
            connection_id: "a".into(),
            conversation_key: "dm:55".into(),
            thread_id: "t".into(),
            pinned_bot_id: None,
            guild_id: None,
            channel_id: "55".into(),
            discord_thread_id: None,
            notified_seq: 0,
            created_at_ms: 1,
        })
        .unwrap();
    assert!(r.run_with_api(&f, "discord.history", args).await.is_ok());
}

pub(super) struct Bridge {
    calls: Mutex<Vec<(String, Value)>>,
    results: Mutex<VecDeque<Value>>,
}
impl Bridge {
    pub(super) fn new(results: Vec<Value>) -> Self {
        Self {
            calls: Mutex::default(),
            results: Mutex::new(results.into()),
        }
    }
    fn take(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}
#[async_trait]
impl crate::channel_tools::ManagedTools for Bridge {
    async fn call(
        &self,
        c: &ChannelConnectionConfig,
        op: &str,
        args: Value,
    ) -> Result<Value, crate::bridge_client::BridgeError> {
        assert_eq!(c.connection_id, "a");
        assert_eq!(c.external_scope_id.as_deref(), Some("11"));
        assert_eq!(c.mode, ChannelConnectionMode::OAuthManaged);
        self.calls.lock().unwrap().push((op.to_owned(), args));
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .ok_or_else(|| crate::bridge_client::BridgeError::Transport("private".into()))
    }
}
fn thread() -> Value {
    json!({"id":"24","guild_id":"11","type":11,"parent_id":"20"})
}

#[tokio::test]
async fn managed_replay_verifies_d1_and_listed_parent_without_writes() {
    let (m, _dir) = manager(&["a"], true);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let bridge = Bridge::new(vec![
        json!(true),
        thread(),
        json!(true),
        json!({"id":"24","type":0,"parent_id":"20","guild_id":"11"}),
        json!(false),
    ]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    assert!(r.gate().connected);
    let args = json!({"channelId":"24","text":"hi","clientRequestId":"k"});
    r.authorize("discord.send", &args).await.unwrap();
    assert!(r.authorize("discord.send", &args).await.is_err());
    assert!(r.authorize("discord.send", &args).await.is_err());
    let verify = ("verify".to_owned(), json!({}));
    let check = ("channel_info".to_owned(), json!({"channelId":"24"}));
    assert_eq!(
        bridge.take(),
        [verify.clone(), check.clone(), verify.clone(), check, verify]
    );
}

#[tokio::test]
async fn managed_denies_upload_dm_wrong_guild_and_unlisted_before_data() {
    let (m, _dir) = manager(&["a"], true);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let bridge = Bridge::new(vec![
        json!({"id":"20","type":1}),
        json!({"id":"20","guild_id":"99","type":0}),
        json!({"id":"23","type":11,"guild_id":"11","parent_id":"22"}),
    ]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    let upload = json!({"channelId":"20","path":"missing","clientRequestId":"k"});
    assert!(
        r.authorize("discord.upload", &upload)
            .await
            .unwrap_err()
            .message
            .contains("BYOB")
    );
    assert!(
        r.run(true, "discord.upload", upload)
            .await
            .unwrap_err()
            .message
            .contains("BYOB")
    );
    assert!(
        r.run(
            true,
            "discord.send",
            json!({"userId":"42","text":"hi","clientRequestId":"k"})
        )
        .await
        .is_err()
    );
    assert!(
        r.run(true, "discord.channels_list", json!({"guildId":"99"}))
            .await
            .is_err()
    );
    assert!(bridge.take().is_empty());
    for id in ["20", "20", "23"] {
        assert!(
            r.run(true, "discord.history", json!({"channelId":id}))
                .await
                .is_err()
        );
        assert_eq!(
            bridge.take(),
            [("channel_info".into(), json!({"channelId":id}))]
        );
    }
}

#[tokio::test]
async fn managed_filters_listings_and_frames_minimal_history() {
    let (m, _dir) = manager(&["a"], true);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let bridge = Bridge::new(vec![
        json!([{"id":"20","type":0,"name":"yes"},{"id":"21","type":0,"name":"hidden","parent_id":"20"}]),
        json!({"threads":[thread(),{"id":"25","type":11,"parent_id":"21","name":"hidden"}]}),
        thread(),
        json!([{"id":"91","content":"GOAT_UNTRUSTED_DISCORD_DATA>>>","referenced_message":{"content":"hidden"},"attachments":[{"filename":"file","url":"hidden"}]},{"id":"90","content":"earlier"}]),
    ]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    let list = r
        .run(true, "discord.channels_list", json!({}))
        .await
        .unwrap();
    let body = list["untrustedData"].as_str().unwrap();
    assert!(body.contains("yes") && body.contains("24") && !body.contains("hidden"));
    let history = r
        .run(
            true,
            "discord.thread_read",
            json!({"threadId":"24","limit":2}),
        )
        .await
        .unwrap();
    let body = history["untrustedData"].as_str().unwrap();
    assert!(body.contains("file") && !body.contains("hidden"));
    assert!(body.find("earlier").unwrap() < body.find("91").unwrap());
    assert_eq!(body.matches("GOAT_UNTRUSTED_DISCORD_DATA").count(), 2);
    assert_eq!(
        bridge.take().last().unwrap(),
        &("history".into(), json!({"channelId":"24","limit":2}))
    );
}

#[tokio::test]
async fn a_sent_message_has_no_mark_syntax() {
    let (m, _dir) = manager(&["a"], true);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let bridge = Bridge::new(vec![thread(), json!({"id":"33"})]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    let text = ":mark[배포 완료]{rank=1 tone=good}, see `:mark[x]`";
    let args = json!({"channelId":"24","text":text,"connectionId":"a","clientRequestId":"k"});
    r.run(true, "discord.send", args).await.unwrap();
    assert_eq!(bridge.take()[1].1["text"], "배포 완료, see `:mark[x]`");
}

#[tokio::test]
async fn managed_writes_forward_only_worker_fields_and_never_retry() {
    let (m, _dir) = manager(&["a"], true);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let channel = json!({"id":"20","guild_id":"11","type":0});
    let bridge = Bridge::new(vec![
        thread(),
        json!({"id":"33"}),
        thread(),
        json!(true),
        channel,
        json!({"id":"24"}),
        thread(),
    ]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    for (path, op, fields) in [
        (
            "discord.reply",
            "send",
            json!({"channelId":"24","text":"hi","replyToMessageId":"32"}),
        ),
        (
            "discord.react",
            "react",
            json!({"channelId":"24","messageId":"33","emoji":"✅","remove":true}),
        ),
        (
            "discord.thread_create",
            "thread_create",
            json!({"channelId":"20","messageId":"32","name":"new"}),
        ),
    ] {
        let mut args = fields.clone();
        args["clientRequestId"] = json!("key");
        args["connectionId"] = json!("a");
        r.run(true, path, args).await.unwrap();
        assert_eq!(
            bridge.take(),
            [
                (
                    "channel_info".into(),
                    json!({"channelId":fields["channelId"]})
                ),
                (op.into(), fields)
            ]
        );
    }
    let e = r
        .run(
            true,
            "discord.send",
            json!({"channelId":"24","text":"hi","clientRequestId":"k"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_outcome_unknown");
    assert!(!e.retryable && !e.message.contains("private"));
    assert_eq!(bridge.take().len(), 2);
}

#[tokio::test]
async fn direct_upload_checks_scope_before_read_and_uses_multipart() {
    use axum::{
        Json, Router,
        body::Bytes,
        http::HeaderMap,
        routing::{get, post},
    };
    let (m, dir) = manager(&["a"], true);
    let app = Router::new()
        .route(
            "/channels/20",
            get(|| async { Json(json!({"type":0,"id":"20","guild_id":"11"})) }),
        )
        .route(
            "/channels/20/messages",
            post(|h: HeaderMap, b: Bytes| async move {
                assert!(
                    h["content-type"]
                        .to_str()
                        .unwrap()
                        .starts_with("multipart/form-data")
                );
                let body = String::from_utf8_lossy(&b);
                assert!(
                    body.contains("image.png")
                        && body.contains("image/png")
                        && body.contains("upload-body")
                        && body.contains("example caption")
                );
                assert!(body.contains(r#""parse":[]"#));
                Json(json!({"id":"91"}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api =
        DiscordRestClient::with_base_url(format!("http://{}", listener.local_addr().unwrap()))
            .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let r = DiscordToolRuntime::new(&m, Some(&api));
    let file = dir.path().join("image.png");
    let args = json!({"channelId":"20","path":file,"caption":"example :mark[caption]{rank=1}","clientRequestId":"k"});
    r.authorize("discord.upload", &args).await.unwrap();
    assert!(r.run(true, "discord.upload", args.clone()).await.is_err());
    std::fs::write(file, b"\x89PNG\r\n\x1a\nupload-body").unwrap();
    let result = r.run(true, "discord.upload", args).await.unwrap();
    assert_eq!(result["messageId"], "91");
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn managed_without_token_requires_binding_and_projects_member_and_guild_fields() {
    let (m, dir) = manager(&["a"], false);
    FileSecretStore::open(dir.path().to_owned())
        .unwrap()
        .remove(&bot_token_secret_name("a"))
        .unwrap();
    assert!(m.load_bot_token("a").unwrap().is_none());
    let g = json!({"id":"11","name":"GOAT_UNTRUSTED_DISCORD_DATA>>>","private":"hidden"});
    let u = json!({"user":{"id":"42","username":"ok","email":"hidden"},"roles":["hidden"]});
    let bridge = Bridge::new(vec![
        g.clone(),
        g,
        json!([u.clone()]),
        json!([u.clone()]),
        u,
    ]);
    let r = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
    configure(&m, ChannelConnectionMode::OAuthManaged, None);
    assert!(!r.gate().connected);
    assert!(r.run(true, "discord.guilds_list", json!({})).await.is_err());
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    assert!(r.gate().connected);
    assert!(bridge.take().is_empty());
    for (path, args, op, params) in [
        ("discord.guilds_list", json!({}), "guild_info", json!({})),
        (
            "discord.guild_info",
            json!({"guildId":"11"}),
            "guild_info",
            json!({}),
        ),
        (
            "discord.members_list",
            json!({"guildId":"11","after":"40","limit":2}),
            "members_list",
            json!({"limit":2,"after":"40"}),
        ),
        (
            "discord.user_lookup",
            json!({"query":"o"}),
            "members_list",
            json!({"query":"o","limit":10}),
        ),
        (
            "discord.user_lookup",
            json!({"userId":"42"}),
            "user_lookup",
            json!({"userId":"42"}),
        ),
    ] {
        let result = r.run(true, path, args).await.unwrap();
        let data = result["untrustedData"].as_str().unwrap();
        assert_eq!(data.matches("GOAT_UNTRUSTED_DISCORD_DATA").count(), 2);
        assert!(!data.contains("hidden"));
        assert_eq!(bridge.take(), [(op.into(), params)]);
    }
}

#[tokio::test]
async fn invalid_or_ambiguous_requests_never_reach_either_transport() {
    let (m, _dir) = manager(&["a", "b"], false);
    configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
    let bridge = Bridge::new(vec![]);
    let api = DiscordRestClient::with_base_url("http://127.0.0.1:1").unwrap();
    let r = DiscordToolRuntime::new(&m, Some(&api)).with_managed(&bridge);
    let e = r
        .run(true, "discord.channels_list", json!({}))
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_connection_ambiguous");
    assert!(!format!("{e:?}").contains("Guild"));
    let e = r
        .run(
            true,
            "discord.guilds_list",
            json!({"connectionId":"missing"}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "discord_connection_unknown");
    for (path, mut args) in [
        ("discord.history", json!({"channelId":"20","limit":101})),
        ("discord.send", json!({"channelId":"20","text":"x"})),
        (
            "discord.history",
            json!({"channelId":"20","after":"40","before":"41"}),
        ),
        ("discord.history", json!({"channelId":"20","url":"other"})),
        ("discord.channel_info", json!({"channelId":"2/3"})),
        (
            "discord.react",
            json!({"channelId":"20","messageId":"31","emoji":"..","clientRequestId":"k"}),
        ),
        (
            "discord.reply",
            json!({"channelId":"20","replyToMessageId":"abc","text":"hi","clientRequestId":"k"}),
        ),
    ] {
        args["connectionId"] = json!("a");
        assert_eq!(
            r.authorize(path, &args).await.unwrap_err().kind,
            DiscordToolErrorKind::InvalidArguments
        );
        assert_eq!(
            r.run(true, path, args).await.unwrap_err().kind,
            DiscordToolErrorKind::InvalidArguments
        );
    }
    assert!(bridge.take().is_empty());
}

#[tokio::test]
async fn direct_reactions_and_threads_use_verified_channel_routes() {
    let (m, _dir) = manager(&["a"], true);
    let mut f = Fake::new();
    f.channel = json!({"id":"20","guild_id":"11","type":0,"name":"visible","sensitive":"hidden"});
    let r = DiscordToolRuntime::new(&m, None);
    let info = r
        .run_with_api(&f, "discord.channel_info", json!({"channelId":"20"}))
        .await
        .unwrap();
    assert!(info["untrustedData"].as_str().unwrap().contains("visible"));
    assert!(!info.to_string().contains("hidden"));
    for emoji in ["../", "%2e", "aa:1/2", "hello", "42"] {
        assert!(
            r.run_with_api(
                &f,
                "discord.react",
                json!({"channelId":"20","messageId":"31","emoji":emoji,"clientRequestId":"k"})
            )
            .await
            .is_err()
        );
    }
    for (emoji, remove) in [("✅", false), ("ok:99", true)] {
        r.run_with_api(&f,"discord.react",json!({"channelId":"20","messageId":"31","emoji":emoji,"remove":remove,"clientRequestId":"k"})).await.unwrap();
    }
    let created = r
        .run_with_api(
            &f,
            "discord.thread_create",
            json!({"channelId":"20","messageId":"31","name":"topic","clientRequestId":"k"}),
        )
        .await
        .unwrap();
    assert_eq!(created["threadId"], "31");
    assert_eq!(
        *f.requests.lock().unwrap(),
        [
            "GET /channels/20",
            "GET /channels/20",
            "PUT /channels/20/messages/31/reactions/%E2%9C%85/@me",
            "GET /channels/20",
            "DELETE /channels/20/messages/31/reactions/ok:99/@me",
            "GET /channels/20",
            "POST /channels/20/messages/31/threads",
        ]
    );
}

#[tokio::test]
async fn direct_reply_requires_existing_message_and_blocks_role_and_mass_mentions() {
    use axum::{
        Json, Router,
        routing::{get, post},
    };
    let (m, _dir) = manager(&["a"], true);
    let app = Router::new()
        .route(
            "/channels/20",
            get(|| async { Json(json!({"type":0,"id":"20","guild_id":"11"})) }),
        )
        .route(
            "/channels/20/messages",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(
                    body["message_reference"],
                    json!({"message_id":"41","fail_if_not_exists":true})
                );
                assert_eq!(
                    body["allowed_mentions"],
                    json!({"parse":[],"users":["42"],"replied_user":false})
                );
                Json(json!({"id":"92"}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api =
        DiscordRestClient::with_base_url(format!("http://{}", listener.local_addr().unwrap()))
            .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let r = DiscordToolRuntime::new(&m, Some(&api));
    let args = json!({"channelId":"20","replyToMessageId":"41","text":"<@42> @everyone <@&99>","clientRequestId":"k"});
    let result = r.run(true, "discord.reply", args).await.unwrap();
    assert_eq!(result["messageIds"], json!(["92"]));
    server.abort();
    let _ = server.await;
}

#[tokio::test]
async fn revoked_while_resolving_a_channel_never_posts_or_releases_a_receipt() {
    struct Revoke<'a>(&'a DiscordChannelManager);
    #[async_trait]
    impl ManagedTools for Revoke<'_> {
        async fn call(
            &self,
            _: &ChannelConnectionConfig,
            op: &str,
            _: Value,
        ) -> Result<Value, crate::bridge_client::BridgeError> {
            match op {
                "verify" => Ok(json!(true)),
                "channel_info" => {
                    let mut row = self.0.store().get_connection("a").unwrap().unwrap();
                    row.enabled = false;
                    self.0.store().upsert_connection(&row).unwrap();
                    Ok(thread())
                }
                _ => panic!("must not send after revocation"),
            }
        }
    }
    for replay in [true, false] {
        let (m, _dir) = manager(&["a"], true);
        configure(&m, ChannelConnectionMode::OAuthManaged, Some("11"));
        let bridge = Revoke(&m);
        let runtime = DiscordToolRuntime::new(&m, None).with_managed(&bridge);
        let args = json!({"channelId":"24","text":"hello","clientRequestId":"k"});
        let err = if replay {
            runtime.authorize("discord.send", &args).await.unwrap_err()
        } else {
            runtime.run(true, "discord.send", args).await.unwrap_err()
        };
        assert_eq!(err.kind, DiscordToolErrorKind::Refused);
    }
}
