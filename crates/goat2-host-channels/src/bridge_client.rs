//! Outbound zero-egress channels bridge HTTP + WebSocket client and bounded pending OAuth store.

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::ChannelPlatform;
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::util::jstr;

mod http;
mod oauth_store;
mod ws;

pub(crate) use http::never_sent;
pub use http::{BridgeClientConfig, BridgeHttpClient, RedeemedOAuthGrant};
pub use oauth_store::{
    BridgeOAuthInit, PendingChannelOAuth, PendingChannelOAuthStore, PendingOAuthAck,
};
pub use ws::{
    BridgeInboundFrame, BridgeInboundHandler, BridgeJwtProvider, BridgeWsExit, BridgeWsRunner,
    BridgeWsState, backoff_with_jitter,
};

pub const DEFAULT_CHANNELS_BRIDGE_URL: &str = "https://channels.trygoat.ai";
pub const CHANNELS_BRIDGE_URL_ENV: &str = "GOAT2_CHANNELS_BRIDGE_URL";
pub const MAX_PENDING_CHANNEL_OAUTH: usize = 16;
pub const PENDING_CHANNEL_OAUTH_TTL_MS: u64 = 10 * 60 * 1000;
pub const BRIDGE_WS_CLOSE_REVOKED: u16 = 4401;
pub const BRIDGE_WS_CLOSE_REVOCATION_SYNC_STALE: u16 = 4503;

#[derive(Debug, Error)]
pub enum BridgeError {
    #[error("invalid bridge configuration: {0}")]
    InvalidConfig(String),
    #[error("invalid bridge request: {0}")]
    InvalidRequest(String),
    #[error("pending OAuth state not found")]
    OAuthStateNotFound,
    #[error("pending OAuth state expired")]
    OAuthStateExpired,
    #[error("pending OAuth platform mismatch")]
    OAuthPlatformMismatch,
    #[error("bridge HTTP error ({status}, {code}): {message}")]
    HttpStatus {
        status: u16,
        code: String,
        message: String,
        retry_after_secs: Option<u64>,
    },
    #[error("bridge transport error: {0}")]
    Transport(String),
    #[error("invalid bridge response: {0}")]
    InvalidResponse(String),
    #[error("random number generation failed")]
    Rng,
    #[error("pending OAuth storage failed: {0}")]
    Storage(String),
}

fn plat_str(p: ChannelPlatform) -> &'static str {
    match p {
        ChannelPlatform::Sidecar => "sidecar",
        ChannelPlatform::Slack => "slack",
        ChannelPlatform::Discord => "discord",
        ChannelPlatform::Telegram => "telegram",
    }
}

fn jreq(v: &Value, k: &str) -> Result<String, BridgeError> {
    jstr(v, k).ok_or_else(|| BridgeError::InvalidResponse(format!("missing {k}")))
}

fn jexp_ms(v: &Value) -> Result<u64, BridgeError> {
    let ms = v.get("expiresAtMs").and_then(Value::as_u64);
    let sec = v.get("expiresAt").and_then(Value::as_u64).map(|s| s * 1000);
    ms.or(sec)
        .ok_or_else(|| BridgeError::InvalidResponse("missing expiresAt".into()))
}

fn sanitize(raw: &str, secrets: &[&str]) -> String {
    let r = goat2_secret_redaction::replacement();
    goat2_secret_redaction::redact_text(&goat2_secret_redaction::redact_exact_needles(
        raw, secrets, r,
    ))
}

pub fn pkce_s256_challenge(code_verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()))
}

fn rand_b64(rng: &SystemRandom) -> Result<String, BridgeError> {
    let mut b = [0u8; 32];
    rng.fill(&mut b).map_err(|_| BridgeError::Rng)?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

#[cfg(test)]
use {
    crate::util::now_ms,
    async_trait::async_trait,
    serde_json::json,
    std::sync::{Arc, Mutex},
    std::time::Duration,
    tokio::sync::{mpsc, watch},
};

#[cfg(test)]
mod tests {
    use super::*;
    use BridgeError::*;
    use ChannelPlatform::{Discord as D, Slack as S, Telegram as T};
    use axum::extract::ws::{CloseFrame, Message as AxumMsg, WebSocketUpgrade};
    use axum::http::{HeaderMap, Uri};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn j(s: &str) -> Value {
        serde_json::from_str(s).unwrap()
    }
    fn fake_jwt(exp: u64) -> String {
        let b = |s: &str| URL_SAFE_NO_PAD.encode(s);
        format!(
            "{}.{}.sig",
            b(r#"{"alg":"EdDSA"}"#),
            b(&format!(r#"{{"exp":{exp}}}"#))
        )
    }
    async fn spawn(app: Router) -> BridgeClientConfig {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });
        BridgeClientConfig::from_base_url(&format!("http://{addr}")).unwrap()
    }

    #[test]
    fn bridge_state_ref_lookup_survives_restart_and_expires() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending_oauth.json");
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        let p = st.issue(S, "s1", None, "cb", true).unwrap();
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", S),
            Err(OAuthStateNotFound)
        ));
        st.attach_bridge_state_ref(&p.state, "jti-a").unwrap();
        drop(st);
        // A restarted host finds the transaction by the bridge's reference and keeps the raw host state.
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        let found = st.peek_by_bridge_state_ref("jti-a", S).unwrap();
        assert_eq!(found.state, p.state);
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", D),
            Err(OAuthPlatformMismatch)
        ));
        assert!(matches!(
            st.peek_by_bridge_state_ref(&p.state, S),
            Err(OAuthStateNotFound)
        ));

        // A file written before hosts stored the reference still loads; its entries match only by state.
        let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy[0]
            .as_object_mut()
            .unwrap()
            .remove("bridge_state_ref");
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let st = PendingChannelOAuthStore::open(path).unwrap();
        assert_eq!(st.peek(&p.state, S).unwrap().bridge_state_ref, None);
        assert!(matches!(
            st.peek_by_bridge_state_ref("jti-a", S),
            Err(OAuthStateNotFound)
        ));

        // An expired entry found by reference is dropped and reported as expired.
        let short = PendingChannelOAuthStore::new(16, 0);
        let e = short.issue(S, "s1", None, "cb", true).unwrap();
        short.attach_bridge_state_ref(&e.state, "jti-b").unwrap();
        assert!(matches!(
            short.peek_by_bridge_state_ref("jti-b", S),
            Err(OAuthStateExpired)
        ));
        assert_eq!(short.len(), 0);
    }

    #[test]
    fn pkce_and_pending_oauth_store() {
        assert_eq!(
            pkce_s256_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let st = PendingChannelOAuthStore::new(16, 600_000);
        let p = st.issue(S, "s1", None, "cb", true).unwrap();
        assert!(
            p.code_challenge.is_some()
                && matches!(st.take(&p.state, D), Err(OAuthPlatformMismatch))
        );
        assert!(
            st.take(&p.state, S).is_ok() && matches!(st.take(&p.state, S), Err(OAuthStateNotFound))
        );
        let z = PendingChannelOAuthStore::new(16, 0);
        let e = z.issue(D, "d1", None, "manual", false).unwrap();
        assert!(matches!(z.take(&e.state, D), Err(OAuthStateExpired)));
        let mut ks = Vec::new();
        for i in 0..18 {
            ks.push(
                st.issue(S, &format!("c{i}"), None, "m", false)
                    .unwrap()
                    .state,
            );
        }
        assert_eq!(
            (
                st.len(),
                st.take(&ks[0], S).is_err(),
                st.take(&ks[17], S).is_ok()
            ),
            (16, true, true)
        );
    }

    /// #5574 (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner): a reader that holds the
    /// store open without delete sharing (a scanner or the search indexer reading the value just written)
    /// makes Windows refuse the replace with os error 5 for a moment. A pending OAuth issue waits that reader
    /// out instead of failing at once; a hold that never clears still fails, keeps the old store and its
    /// in-memory entries, and leaves no temporary behind.
    #[cfg(windows)]
    #[test]
    fn pending_oauth_store_waits_out_a_reader_without_delete_sharing() {
        use std::os::windows::fs::OpenOptionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending_oauth.json");
        let st = PendingChannelOAuthStore::open(path.clone()).unwrap();
        st.issue(S, "s0", None, "cb", false).unwrap();
        // FILE_SHARE_READ | FILE_SHARE_WRITE, no FILE_SHARE_DELETE.
        let hold = || {
            std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1 | 2)
                .open(&path)
                .unwrap()
        };
        let reader = hold();
        let watched = dir.path().to_path_buf();
        let release = std::thread::spawn(move || {
            // Hold the store until the write has made its temporary (the replace comes next), and 300 ms more,
            // so the replace meets the reader; give up waiting after 10 s.
            let has_temporary = || {
                std::fs::read_dir(&watched)
                    .unwrap()
                    .flatten()
                    .any(|e| e.file_name().to_string_lossy().contains(".tmp."))
            };
            for _ in 0..2000 {
                if has_temporary() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(300));
            drop(reader);
        });
        let issued = st.issue(S, "s1", None, "cb", true);
        release.join().unwrap();
        let issued = issued.unwrap();
        assert_eq!(
            PendingChannelOAuthStore::open(path.clone()).unwrap().len(),
            2
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let reader = hold();
        let refused = st.issue(D, "d1", None, "cb", false);
        drop(reader);
        assert!(
            matches!(&refused, Err(Storage(e)) if e.starts_with("rename pending OAuth store")),
            "{refused:?}"
        );
        assert_eq!(st.len(), 2);
        assert_eq!(
            PendingChannelOAuthStore::open(path.clone()).unwrap().len(),
            2
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(st.take(&issued.state, S).is_ok());
    }

    #[tokio::test]
    async fn bridge_http_client_endpoints() {
        async fn h(uri: Uri, hdr: HeaderMap, Json(b): Json<Value>) -> Json<Value> {
            assert_eq!(hdr["authorization"], "Bearer j");
            assert_eq!(hdr["x-goat-node-id"], "n1");
            Json(j(match uri.path() {
                "/v1/channels/slack/oauth/init" => {
                    r#"{"authorizeUrl":"https://slack.com/o","expiresAt":1800000000}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","botUserId":"U1BOT","authedUserId":"U1OWNER","botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs-nested"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","authed_user":{"id":"U2NESTED"},"botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "slack"
                        && b["handoffCode"] == "hs-generic"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"slack","connectionId":"s1","teamId":"T1","userId":"acct_goat_not_slack","botToken":"xoxb-CANARY","expiresIn":60}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "discord"
                        && b["handoffCode"] == "hd"
                        && b["hostState"] == "host-state-0123456789" =>
                {
                    r#"{"handoff":{"platform":"discord","connectionId":"d1","guildId":"G7"}}"#
                }
                "/v1/channels/oauth/redeem"
                    if b["platform"] == "telegram"
                        && b["handoffCode"] == "ht"
                        && b["hostState"] == "n1" =>
                {
                    r#"{"handoff":{"platform":"telegram","connectionId":"tg-1","chatId":"9988","telegramUserId":"55"}}"#
                }
                "/v1/channels/telegram/deeplink/start" => {
                    r#"{"deepLinkUrl":"https://t.me/GoatDevBot?start=n1","nonce":"n1","expiresAt":1800000000}"#
                }
                "/v1/channels/discord/send" => r#"{"ok":true,"messageId":"m1"}"#,
                _ => r#"{"ok":true}"#,
            }))
        }
        let cfg = spawn(Router::new().fallback(post(h))).await;
        let (c, st) = (BridgeHttpClient::new(cfg).unwrap(), "host-state-0123456789");
        let r0 = c
            .init_oauth("j", "n1", S, "s1", st, "manual", None)
            .await
            .unwrap();
        let sg = c.redeem_oauth("j", "n1", S, "hs", st, None).await.unwrap();
        let dg = c
            .redeem_oauth("j", "n1", D, "hd", st, Some("v1"))
            .await
            .unwrap();
        let tg = c
            .start_telegram_deeplink("j", "n1", "tg-1", Some("g"))
            .await
            .unwrap();
        let tgr = c
            .redeem_oauth("j", "n1", T, "ht", &tg.state, None)
            .await
            .unwrap();
        c.unbind_scope("j", "n1", S, "T1").await.unwrap();
        let out = c
            .send_managed_outbound("j", "n1", D, json!({"c":"hi"}))
            .await
            .unwrap();
        assert!(
            r0.start.authorize_url.contains("slack.com") && !format!("{sg:?}").contains("CANARY")
        );
        assert!(matches!(
            sg,
            RedeemedOAuthGrant::Slack {
                ref team_id,
                ref authed_user_id,
                ..
            } if team_id == "T1" && authed_user_id.as_deref() == Some("U1OWNER")
        ));
        let sg_nested = c
            .redeem_oauth("j", "n1", S, "hs-nested", st, None)
            .await
            .unwrap();
        assert!(matches!(
            sg_nested,
            RedeemedOAuthGrant::Slack {
                ref authed_user_id,
                ..
            } if authed_user_id.as_deref() == Some("U2NESTED")
        ));
        let sg_generic = c
            .redeem_oauth("j", "n1", S, "hs-generic", st, None)
            .await
            .unwrap();
        assert!(matches!(
            sg_generic,
            RedeemedOAuthGrant::Slack {
                authed_user_id: None,
                ..
            }
        ));
        assert!(matches!(dg, RedeemedOAuthGrant::Discord { ref guild_id, .. } if guild_id == "G7"));
        assert!(
            matches!(tgr, RedeemedOAuthGrant::Telegram { ref chat_id, .. } if chat_id == "9988")
        );
        assert_eq!(
            (
                tg.deep_link_bot_handle.as_deref(),
                out["messageId"].as_str()
            ),
            (Some("@GoatDevBot"), Some("m1"))
        );
        assert!(BridgeClientConfig::from_base_url("http://evil.example.com").is_err());
    }

    #[async_trait]
    impl BridgeJwtProvider for Mutex<String> {
        async fn current_jwt(&self) -> Option<String> {
            Some(self.lock().unwrap().clone())
        }
    }

    struct RecordingHandler {
        tx: mpsc::Sender<BridgeInboundFrame>,
        fail_text: Option<&'static str>,
    }
    #[async_trait]
    impl BridgeInboundHandler for RecordingHandler {
        async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
            if let Some(needle) = self.fail_text
                && let BridgeInboundFrame::SlackEvent(ref v) = frame
                && v["text"] == needle
            {
                return Err("transient delivery error".into());
            }
            let _ = self.tx.send(frame).await;
            Ok(())
        }
    }

    /// Handles a message for as long as its run lasts, until Stop is pressed.
    struct RunUntilStop(tokio::sync::Notify);
    #[async_trait]
    impl BridgeInboundHandler for RunUntilStop {
        async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String> {
            if frame.is_stop() {
                self.0.notify_one();
            } else {
                self.0.notified().await;
            }
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_stop_press_overtakes_the_message_whose_run_it_ends() {
        for stop in [
            json!({"platform": "slack", "kind": "interaction"}),
            json!({"platform": "discord", "text": "goat:stop:abc"}),
            json!({"platform": "telegram", "text": "goat:stop:abc"}),
        ] {
            let (acks, mut acked) = mpsc::unbounded_channel();
            let app = Router::new().route(
                "/v1/host/connect",
                get(move |ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut s| async move {
                        let mut stop = stop;
                        stop["dedupKey"] = json!("stop");
                        let message =
                            json!({"platform": "slack", "kind": "message", "dedupKey": "message"});
                        for event in [message, stop] {
                            let frame = json!({"type": "inbound_event", "event": event});
                            let _ = s.send(AxumMsg::Text(frame.to_string().into())).await;
                        }
                        while let Some(Ok(AxumMsg::Text(t))) = s.recv().await {
                            let v = j(t.as_str());
                            if v["type"] == "ack" {
                                let _ = acks.send(v["dedupKey"].as_str().unwrap().to_owned());
                            }
                        }
                    })
                }),
            );
            let jwt = Arc::new(Mutex::new(fake_jwt(now_ms() / 1000 + 3600)));
            let handler = Arc::new(RunUntilStop(Default::default()));
            let (stop_tx, stop_rx) = watch::channel(false);
            let (runner, _state) = BridgeWsRunner::new(spawn(app).await, "n1", jwt, handler);
            let running = tokio::spawn(async move { runner.run(stop_rx).await });
            let both = async { [acked.recv().await.unwrap(), acked.recv().await.unwrap()] };
            let mut both = tokio::time::timeout(Duration::from_secs(10), both)
                .await
                .expect("Stop waited behind the message");
            both.sort();
            assert_eq!(both, ["message", "stop"]);
            stop_tx.send(true).unwrap();
            running.await.unwrap();
        }
    }

    #[tokio::test]
    async fn bridge_ws_auth_refresh_delivery_ack_4401_and_4503() {
        let (init_e, ref_e) = (now_ms() / 1000 + 1, now_ms() / 1000 + 3600);
        let (jwt, next) = (Arc::new(Mutex::new(fake_jwt(init_e))), fake_jwt(ref_e));
        let cnt: Arc<[AtomicUsize; 5]> = Arc::default();
        let (jw_s, nx_s, ct_s) = (jwt.clone(), next, cnt.clone());
        let app = Router::new().route("/v1/host/connect", get(move |h: HeaderMap, ws: WebSocketUpgrade| {
            let (n, jw_s, nx_s, ct_s) = (ct_s[0].fetch_add(1, Ordering::SeqCst), jw_s.clone(), nx_s.clone(), ct_s.clone());
            async move {
                assert_eq!(h["x-goat-node-id"], "n1");
                if n == 0 { *jw_s.lock().unwrap() = nx_s; }
                ws.on_upgrade(move |mut s| async move {
                    let close = |code| AxumMsg::Close(Some(CloseFrame { code, reason: "".into() }));
                    let txt = |v: Value| AxumMsg::Text(v.to_string().into());
                    if n != 0 { let _ = s.send(close(BRIDGE_WS_CLOSE_REVOKED)).await; return; }
                    let ev1 = json!({"type":"connected","expiresAt":init_e});
                    let ev2 = j(r#"{"type":"inbound_event","deliveryId":"del-ok-1","event":{"platform":"slack","kind":"message","dedupKey":"dk-1","text":"ok"}}"#);
                    let ev_fail = j(r#"{"type":"inbound_event","deliveryId":"del-fail-1","event":{"platform":"slack","kind":"message","dedupKey":"dk-fail","text":"FAIL_ME"}}"#);
                    let ev3 = j(r#"{"type":"telegram_deeplink_bound","deliveryId":"del-ok-2","connectionId":"tg-1","chatId":"9988"}"#);
                    for ev in [ev1, ev2, ev_fail, ev3] { let _ = s.send(txt(ev)).await; }
                    let mut refreshed = false;
                    while let Some(Ok(AxumMsg::Text(t))) = s.recv().await {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap();
                        if v["type"] == "ack" && v["dedupKey"] == "dk-1" { ct_s[2].fetch_add(1, Ordering::SeqCst); }
                        if v["type"] == "delivery_ack" && matches!(v["deliveryId"].as_str(), Some("del-ok-1" | "del-ok-2")) {
                            ct_s[3].fetch_add(1, Ordering::SeqCst);
                        }
                        if v["type"] == "delivery_ack" && v["deliveryId"] == "del-fail-1" {
                            ct_s[4].fetch_add(1, Ordering::SeqCst);
                        }
                        if v["type"] == "auth_refresh" && !refreshed {
                            refreshed = true;
                            ct_s[1].fetch_add(1, Ordering::SeqCst);
                            let _ = s.send(txt(json!({"type":"auth_ok","expiresAt":ref_e}))).await;
                        }
                        if refreshed && ct_s[2].load(Ordering::SeqCst) >= 1 && ct_s[3].load(Ordering::SeqCst) >= 2 {
                            let _ = s.send(close(BRIDGE_WS_CLOSE_REVOCATION_SYNC_STALE)).await;
                            break;
                        }
                    }
                })
            }
        }));
        let (tx, mut rx) = mpsc::channel(16);
        let (_stx, srx) = watch::channel(false);
        let ms = Duration::from_millis;
        let handler = Arc::new(RecordingHandler {
            tx,
            fail_text: Some("FAIL_ME"),
        });
        let (mut runner, s_rx) = BridgeWsRunner::new(spawn(app).await, "n1", jwt, handler);
        (runner.backoff_base, runner.backoff_max, runner.lead_secs) = (ms(20), ms(50), 5);
        let (exit, st) = (runner.run(srx).await, *s_rx.borrow());
        let ld = |i: usize| cnt[i].load(Ordering::SeqCst);
        let (f1, f2) = (rx.recv().await.unwrap(), rx.recv().await.unwrap());
        assert_eq!((exit, st), (BridgeWsExit::Revoked, BridgeWsState::Revoked));
        assert_eq!([ld(0), ld(1), ld(2), ld(3), ld(4)], [2, 1, 1, 2, 0]);
        assert!(matches!(f1, BridgeInboundFrame::SlackEvent(_)));
        assert!(
            matches!(f2, BridgeInboundFrame::TelegramDeeplinkBound { ref chat_id, .. } if chat_id == "9988")
        );
    }
}
