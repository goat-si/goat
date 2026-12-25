//! `goat2 config` subcommand handlers (`keys`, `export`).

use std::path::Path;

use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ConfigCommand;
use crate::cli::client::{HostClient, scrub_text};

/// Executes a `goat2 config` subcommand.
pub async fn execute(data_dir: &Path, command: &ConfigCommand) -> CliOutcome {
    match command {
        ConfigCommand::Keys => execute_keys(),
        ConfigCommand::Export => execute_export(data_dir).await,
    }
}

fn execute_keys() -> CliOutcome {
    let keys: Vec<Value> = crate::control::settings::all_setting_descriptors()
        .iter()
        .map(|desc| {
            json!({
                "key": desc.key,
                "type": desc.value_type,
                "scope": if desc.agent_writable { "agent" } else { "person_only" },
                "agentWritable": desc.agent_writable,
                "description": desc.description,
            })
        })
        .collect();
    CliOutcome::Applied(json!({ "keys": keys }))
}

async fn execute_export(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_settings().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let settings = match res {
        Ok(s) => s,
        Err(err) => return err,
    };

    let mut val = match serde_json::to_value(&settings) {
        Ok(v) => v,
        Err(err) => {
            return CliOutcome::error(
                "protocol_error",
                scrub_text(&format!("failed to encode settings: {err}"), &secrets),
            );
        }
    };
    val["storageCleanup"] = settings.storage_cleanup.shown();
    crate::control::redact_value(&mut val, &secrets);
    CliOutcome::Applied(json!({ "settings": val }))
}
