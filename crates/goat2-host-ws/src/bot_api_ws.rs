//! B-08 Settings > Bots > API (`ClientFrame::BotApi`), answered by the WebSocket layer for this
//! computer's bots. The answer to `enable` and `rotate_key` carries the new key once, so the frame
//! never enters the command path, its dedupe cache or its log. A paired phone reaches only the
//! reads (`phone_policy::bot_api_policy`); peers never reach it (their settings frames are listed).

use goat2_contracts::{ClientFrame, CommandValue};
use goat2_host_core::gateway::bot_api::{self as keys, BotApiStoreError};

use crate::api::{CommandReply, Reason, WsHost, command_error};

/// The owner the API grant of this computer's bots comes from: this machine's device identity.
fn owner_account_id(data_dir: &std::path::Path) -> String {
    goat2_fleet::identity::device_id(data_dir, || uuid::Uuid::new_v4().to_string())
        .map_or_else(|_| "device:local".to_owned(), |id| format!("device:{id}"))
}

fn store_error(error: BotApiStoreError) -> goat2_contracts::CommandError {
    match error {
        BotApiStoreError::Unreadable => command_error(
            Reason::NotAvailable,
            "The bot API key store could not be read. Repair or remove bot-api.json in GOAT's data folder.",
        ),
        BotApiStoreError::NotEnabled => command_error(
            Reason::InvalidRequest,
            "The bot API is not on for this bot.",
        ),
        BotApiStoreError::WriteFailed => {
            command_error(Reason::Internal, "The bot API settings could not be saved.")
        }
    }
}

/// Runs one `bot_api` frame for a bot of this host.
pub async fn command(host: &dyn WsHost, frame: ClientFrame) -> CommandReply {
    let ClientFrame::BotApi {
        client_request_id,
        request,
        ..
    } = frame
    else {
        return Err(command_error(Reason::Internal, "not a bot_api frame"));
    };
    if client_request_id.trim().is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    let Some(data_dir) = host.bot_api_data_dir() else {
        return Err(command_error(
            Reason::NotAvailable,
            "This host does not serve the bot API.",
        ));
    };
    if !host
        .bots()
        .iter()
        .any(|bot| &bot.bot_id == request.bot_id())
    {
        return Err(command_error(Reason::BotNotFound, "bot not found"));
    }
    let result = tokio::task::spawn_blocking(move || {
        let owner = owner_account_id(&data_dir);
        keys::apply_op(&keys::service(&data_dir).store, request, &owner)
    })
    .await
    .map_err(|_| command_error(Reason::Internal, "the bot API command did not finish"))?
    .map_err(store_error)?;
    Ok(CommandValue {
        bot_api: Some(Box::new(result)),
        ..CommandValue::default()
    })
}
