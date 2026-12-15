use super::*;

#[tokio::test]
async fn telegram_discovery_and_dispatch_follow_the_live_connection() {
    let (url, host) = serve().await;
    for connected in [false, true] {
        host.telegram_gate.lock().unwrap().connected = connected;
        let listing = rpc(&url, "listing-full", "tools/list", json!({})).await;
        let described = call(
            &url,
            "good",
            "goat_describe",
            json!({"resource":"telegram"}),
        )
        .await;
        assert_eq!(described.to_string().contains("telegram.send"), connected);
        for path in goat2_contracts::TELEGRAM_TOOL_PATHS {
            let name = format!("goat_{}", path.replace('.', "_"));
            assert_eq!(
                listing["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["name"] == name),
                connected
            );
            let response = call(&url, "good", "goat_call", json!({"path":path,"args":{}})).await;
            if connected {
                assert_eq!(response["value"]["ran"], path);
            } else {
                assert_eq!(response["error"]["reason"], "telegram_not_connected");
                assert!(host.telegram_calls.lock().unwrap().is_empty());
            }
        }
    }
}

#[tokio::test]
async fn keyed_channel_receipts_do_not_survive_access_revocation() {
    let (url, host) = serve().await;
    host.telegram_gate.lock().unwrap().connected = true;
    host.discord_gate.lock().unwrap().connected = true;
    for (path, destination) in [("discord.send", "channelId"), ("telegram.send", "chatId")] {
        let input = json!({"path":path,"args":{(destination):"123456789012345678","text":"hello","clientRequestId":"receipt"}});
        host.deny_channel_action.store(false, Ordering::SeqCst);
        let sent = call(&url, "good", "goat_call", input.clone()).await;
        assert_eq!(sent["value"]["ran"], path, "{sent}");
        let repeat = call(&url, "good", "goat_call", input.clone()).await;
        assert_eq!(repeat["value"]["ran"], path);
        host.channel_selection.fetch_add(1, Ordering::SeqCst);
        let changed = call(&url, "good", "goat_call", input.clone()).await;
        assert_eq!(
            changed["error"]["reason"], "idempotency_mismatch",
            "{changed}"
        );
        host.deny_channel_action.store(true, Ordering::SeqCst);
        let denied = call(&url, "good", "goat_call", input).await;
        assert_eq!(
            denied["error"]["reason"], "channel_action_denied",
            "{denied}"
        );
    }
    assert_eq!(*host.discord_calls.lock().unwrap(), ["discord.send"]);
    assert_eq!(*host.telegram_calls.lock().unwrap(), ["telegram.send"]);
}
