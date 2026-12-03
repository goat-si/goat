//! Moved to goat2-host-kit (PART_HOT Wave 0a); `crate::auth::...` keeps resolving.

pub use goat2_host_kit::auth::*;

// Tests that need goat2-host itself (a whole host through server::start, or diagnostics::HostLogWriter)
// stay here (PART_HOT section 4.4).
#[cfg(test)]
mod tests {
    mod ws_ticket {
        use crate::auth::ws_ticket::*;
        use axum::http::StatusCode;
        use axum::http::header::AUTHORIZATION;

        #[tokio::test]
        async fn ws_upgrade_accepts_single_use_ticket_and_rejects_replay_or_invalid() {
            let dir = tempfile::tempdir().unwrap();
            let cfg = crate::config::HostConfig {
                data_dir: dir.path().to_path_buf(),
                port: 0,
                ui_token: Some("ws-ticket-test-token".to_owned()),
                engine: crate::config::EngineChoice::Fake,
                codex_bin: None,
                claude_bin: None,
                grok_bin: None,
                fx_bin: None,
                antigravity_bin: None,
                exit_on_stdin_close: false,
                owner: crate::config::HostOwner::App,
                owner_id: None,
            };
            let running = crate::server::start(cfg).await.unwrap();
            let port = running.ready.port;
            let token = running.ui_token.clone();
            let client = reqwest::Client::new();

            // Mint a single-use ticket over POST /auth/ws-ticket.
            let resp = client
                .post(format!("http://127.0.0.1:{port}{WS_TICKET_PATH}"))
                .header(AUTHORIZATION, format!("Bearer {token}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let minted: MintedWsTicket = resp.json().await.unwrap();

            // First WS upgrade with ?ticket=<ticket> succeeds.
            let ws_url = format!("ws://127.0.0.1:{port}/ws?ticket={}", minted.ticket);
            let (mut socket, upgrade_resp) =
                tokio_tungstenite::connect_async(&ws_url).await.unwrap();
            assert_eq!(upgrade_resp.status(), StatusCode::SWITCHING_PROTOCOLS);
            let _ = socket.close(None).await;

            // Replaying the same ticket MUST fail with 401 Unauthorized.
            let replay = tokio_tungstenite::connect_async(&ws_url).await;
            match replay {
                Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
                }
                other => panic!("expected 401 on replayed ticket, got {other:?}"),
            }

            // Invalid ?ticket= MUST be rejected immediately even if ?token= is also supplied.
            let invalid_with_token =
                format!("ws://127.0.0.1:{port}/ws?ticket=invalid&token={token}");
            match tokio_tungstenite::connect_async(&invalid_with_token).await {
                Err(tokio_tungstenite::tungstenite::Error::Http(resp)) => {
                    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
                }
                other => panic!("expected 401 on invalid ticket, got {other:?}"),
            }

            // Backward compatibility: ?token=<ui_token> still connects when ?ticket= is omitted.
            let legacy_url = format!("ws://127.0.0.1:{port}/ws?token={token}");
            let (mut legacy_sock, legacy_resp) =
                tokio_tungstenite::connect_async(&legacy_url).await.unwrap();
            assert_eq!(legacy_resp.status(), StatusCode::SWITCHING_PROTOCOLS);
            let _ = legacy_sock.close(None).await;

            running.shutdown().await;
        }
    }

    mod client_tokens {
        use crate::auth::client_tokens::*;
        use crate::diagnostics::{HostLogLevel, HostLogWriter};
        use std::fs;

        #[test]
        fn debug_and_redaction_scrub_raw_tokens_including_host_log() {
            let dir = tempfile::tempdir().unwrap();
            let store = ClientTokenStore::new(dir.path());

            let created = store
                .create(CreateClientTokenRequest {
                    label: "Redaction Test".to_owned(),
                    mode: None,
                    scopes: None,
                    ttl_secs: None,
                })
                .unwrap();

            // Debug never exposes the raw token.
            let dbg = format!("{created:?}");
            assert!(!dbg.contains(&created.token));
            assert!(dbg.contains("[REDACTED]"));

            // Direct text redaction scrubs bare tokens.
            let msg = format!(
                "Authorization: Bearer {} and second {}",
                created.token, created.token
            );
            let scrubbed = redact_client_tokens(&msg);
            assert!(!scrubbed.contains(&created.token));
            assert_eq!(
                scrubbed,
                "Authorization: Bearer [REDACTED] and second [REDACTED]"
            );

            // Recursive JSON value redaction scrubs strings, nested arrays/objects, and keys.
            let mut val = serde_json::json!({
                "header": format!("Bearer {}", created.token),
                "nested": {
                    "list": [created.token, "safe-value"],
                    created.token.clone(): "key-secret"
                }
            });
            redact_client_tokens_value(&mut val);
            let serialized = serde_json::to_string(&val).unwrap();
            assert!(!serialized.contains(&created.token));
            assert!(serialized.contains("[REDACTED]"));
            assert!(serialized.contains("safe-value"));

            // HostLogWriter::record scrubs bare goat_mcp_... tokens from both message and fields.
            let writer = HostLogWriter::open(dir.path()).unwrap();
            writer.record(
                HostLogLevel::Warn,
                "mcp.auth",
                format!("rejected client token {}", created.token),
                Some(serde_json::json!({
                    "presented": created.token,
                    "nested": [format!("prefix {} suffix", created.token)]
                })),
            );

            let recent = writer.recent(10, None, None);
            assert_eq!(recent.len(), 1);
            assert!(!recent[0].message.contains(&created.token));
            assert!(recent[0].message.contains("[REDACTED]"));
            let recent_fields = serde_json::to_string(&recent[0].fields).unwrap();
            assert!(!recent_fields.contains(&created.token));
            assert!(recent_fields.contains("[REDACTED]"));

            let on_disk = fs::read_to_string(writer.path()).unwrap();
            assert!(!on_disk.contains(&created.token));
            assert!(on_disk.contains("[REDACTED]"));
        }
    }
}
