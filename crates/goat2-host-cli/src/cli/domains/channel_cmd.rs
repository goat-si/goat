//! `goat2 channel` subcommand handlers (`list`, `status`).

use std::path::Path;

use goat2_contracts::PhoneRow;
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ChannelCommand;
use crate::cli::client::HostClient;

/// Executes a `goat2 channel` subcommand.
pub async fn execute(data_dir: &Path, command: &ChannelCommand) -> CliOutcome {
    match command {
        ChannelCommand::List => execute_list(data_dir).await,
        ChannelCommand::Status => execute_status(data_dir).await,
    }
}

async fn fetch_phones_optional(
    client: &mut HostClient,
) -> Result<(Vec<PhoneRow>, bool), CliOutcome> {
    match client.get_phones().await {
        Ok(phones) => Ok((phones, true)),
        Err(CliOutcome::Error { ref code, .. }) if code == "not_available" => {
            Ok((Vec::new(), false))
        }
        Err(err) => Err(err),
    }
}

async fn execute_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let settings = match client.get_settings().await {
        Ok(s) => s,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let bots = match client.get_bots().await {
        Ok(b) => b,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let host_status = match client.get_host_status().await {
        Ok(s) => s,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let (phones, phones_available) = match fetch_phones_optional(&mut client).await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let secrets = client.secrets().to_vec();
    client.close().await;

    let phones_available =
        phones_available || host_status.get("phones").is_some_and(|v| !v.is_null());

    let mut channels: Vec<Value> = Vec::with_capacity(bots.len() + phones.len());
    for bot in &bots {
        channels.push(json!({
            "kind": "bot",
            "id": bot.bot_id.as_str(),
            "name": bot.name,
            "role": bot.role,
            "sessionThreadId": bot.session_thread_id.as_str(),
            "status": "active",
        }));
    }
    for phone in &phones {
        channels.push(json!({
            "kind": "phone",
            "id": phone.id,
            "name": phone.name,
            "platform": phone.platform,
            "connected": phone.connected,
            "status": if phone.connected { "connected" } else { "disconnected" },
        }));
    }

    let mut payload = json!({
        "channels": channels,
        "bots": bots,
        "phones": phones,
        "phonesAvailable": phones_available,
        "alertsPolicy": settings.goat_bot_alerts,
        "externalMcpCount": settings.mcp_servers.len(),
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_status(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let settings = match client.get_settings().await {
        Ok(s) => s,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let host_status = match client.get_host_status().await {
        Ok(s) => s,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let attention = match client.get_attention().await {
        Ok(a) => a,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let bots = match client.get_bots().await {
        Ok(b) => b,
        Err(err) => {
            client.close().await;
            return err;
        }
    };
    let (phones, phones_available) = match fetch_phones_optional(&mut client).await {
        Ok(p) => p,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let secrets = client.secrets().to_vec();
    client.close().await;

    let phones_available =
        phones_available || host_status.get("phones").is_some_and(|v| !v.is_null());
    let phones_connected = phones.iter().filter(|p| p.connected).count();
    let host_pressure = host_status
        .get("pressure")
        .and_then(|p| p.get("level"))
        .cloned()
        .unwrap_or_else(|| Value::String("unknown".to_owned()));

    let mut payload = json!({
        "alertsPolicy": settings.goat_bot_alerts,
        "botCount": bots.len(),
        "phonesAvailable": phones_available,
        "phonesTotal": phones.len(),
        "phonesConnected": phones_connected,
        "recentAttentionCount": attention.len(),
        "recentAttentionBestEffort": true,
        "externalMcpCount": settings.mcp_servers.len(),
        "hostPressure": host_pressure,
    });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}
