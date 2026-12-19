//! CLI subcommand handler for `goat2 bot ...`.
//!
//! Lists, inspects, creates, and updates host-managed bot profiles via the verified
//! WebSocket API.

use std::path::Path;

use goat2_contracts::{
    BotFace, BotId, BotProfile, ClientFrame, ModelSelection, ProviderInstanceId,
    ServerProviderEntry,
};
use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::BotCommand;
use crate::cli::client::{COMMAND_TIMEOUT, HostClient, scrub_text};

const MAX_BOT_INSTRUCTIONS_BYTES: usize = 16 * 1024;
const DEFAULT_BOT_FACE_SHAPE: &str = "circle";
const DEFAULT_BOT_FACE_COLOR: &str = "#4f46e5";

/// Executes a parsed `bot` subcommand against the running host at `data_dir`.
pub async fn execute(data_dir: &Path, command: &BotCommand) -> CliOutcome {
    match command {
        BotCommand::List => execute_list(data_dir).await,
        BotCommand::Get { bot_id } => execute_get(data_dir, bot_id).await,
        BotCommand::Create {
            name,
            provider,
            model,
            instructions,
        } => {
            execute_create(
                data_dir,
                name,
                provider.as_deref(),
                model.as_deref(),
                instructions.as_deref(),
            )
            .await
        }
        BotCommand::Update {
            bot_id,
            name,
            provider,
            model,
            instructions,
        } => {
            execute_update(
                data_dir,
                bot_id,
                name.as_deref(),
                provider.as_deref(),
                model.as_deref(),
                instructions.as_deref(),
            )
            .await
        }
    }
}

fn summarize_bot(bot: &BotProfile) -> Value {
    json!({
        "botId": bot.bot_id.as_str(),
        "name": bot.name,
        "purpose": bot.purpose,
        "role": bot.role,
        "sessionThreadId": bot.session_thread_id.as_str(),
        "defaultModelSelection": bot.default_model_selection,
        "instructions": bot.instructions,
    })
}

fn pick_default_model(entry: &ServerProviderEntry) -> Option<String> {
    let models = &entry.probe.models;
    models
        .iter()
        .find(|m| m.is_default == Some(true) && m.is_legacy != Some(true))
        .or_else(|| models.iter().find(|m| m.is_legacy != Some(true)))
        .or_else(|| models.first())
        .map(|m| m.slug.clone())
}

async fn execute_list(data_dir: &Path) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_bots().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let bots = match res {
        Ok(list) => list,
        Err(err) => return err,
    };

    let summaries: Vec<Value> = bots.iter().map(summarize_bot).collect();
    let mut payload = json!({ "bots": summaries });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_get(data_dir: &Path, bot_id: &str) -> CliOutcome {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let res = client.get_bots().await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let bots = match res {
        Ok(list) => list,
        Err(err) => return err,
    };

    let Some(bot) = bots.into_iter().find(|b| b.bot_id.as_str() == bot_id) else {
        return CliOutcome::error(
            "bot_not_found",
            scrub_text(&format!("bot not found: {bot_id}"), &secrets),
        );
    };

    let mut payload = json!({ "bot": summarize_bot(&bot) });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn resolve_create_model_selection(
    client: &mut HostClient,
    provider: Option<&str>,
    model: Option<&str>,
) -> Result<ModelSelection, CliOutcome> {
    let explicit_provider = provider.map(str::trim).filter(|s| !s.is_empty());
    let explicit_model = model.map(str::trim).filter(|s| !s.is_empty());

    if let (Some(p), Some(m)) = (explicit_provider, explicit_model) {
        return Ok(ModelSelection {
            instance_id: ProviderInstanceId::from(p),
            model: m.to_owned(),
            options: None,
        });
    }

    let providers = client.get_providers().await?;
    let settings = client.get_settings().await?;
    let default_selection = settings.text_generation_model_selection;

    let instance_id = if let Some(p) = explicit_provider {
        ProviderInstanceId::from(p)
    } else if let Some(entry) = providers
        .iter()
        .find(|p| p.enabled && p.instance_id == default_selection.instance_id)
        .or_else(|| providers.iter().find(|p| p.enabled))
    {
        entry.instance_id.clone()
    } else {
        default_selection.instance_id.clone()
    };

    let resolved_model = if let Some(m) = explicit_model {
        m.to_owned()
    } else {
        providers
            .iter()
            .find(|p| p.instance_id == instance_id)
            .and_then(pick_default_model)
            .unwrap_or_else(|| default_selection.model.clone())
    };

    if instance_id.as_str().is_empty() || resolved_model.is_empty() {
        return Err(CliOutcome::error(
            "invalid_arguments",
            "unable to resolve a default provider and model; specify --provider and --model",
        ));
    }

    Ok(ModelSelection {
        instance_id,
        model: resolved_model,
        options: None,
    })
}

async fn execute_create(
    data_dir: &Path,
    name: &str,
    provider: Option<&str>,
    model: Option<&str>,
    instructions: Option<&str>,
) -> CliOutcome {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() {
        return CliOutcome::error("invalid_arguments", "bot name must not be empty");
    }
    if instructions.is_some_and(|text| text.len() > MAX_BOT_INSTRUCTIONS_BYTES) {
        return CliOutcome::error(
            "invalid_request",
            "bot instructions must fit in 16384 UTF-8 bytes",
        );
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let model_selection = match resolve_create_model_selection(&mut client, provider, model).await {
        Ok(selection) => selection,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let face = BotFace {
        shape: DEFAULT_BOT_FACE_SHAPE.to_owned(),
        color: DEFAULT_BOT_FACE_COLOR.to_owned(),
        goat: false,
        image_url: None,
        image_crop: None,
    };
    let purpose = format!("Bot {trimmed_name}");

    let req_id = client.next_id("bot-create");
    let frame = ClientFrame::CreateBot {
        runtime_mode: None,
        final_confirm: None,
        machine: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        name: trimmed_name.to_owned(),
        purpose: purpose.clone(),
        face,
        model_selection: model_selection.clone(),
        approved_fallbacks: None,
    };

    let created_val = match client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await {
        Ok(val) => val,
        Err(err) => {
            client.close().await;
            return err;
        }
    };

    let mut bot_profile = created_val.as_ref().and_then(|v| v.bot.as_deref().cloned());
    let created_bot_id = bot_profile
        .as_ref()
        .map(|b| b.bot_id.clone())
        .or_else(|| created_val.as_ref().and_then(|v| v.bot_id.clone()));
    let created_thread_id = bot_profile
        .as_ref()
        .map(|b| b.session_thread_id.clone())
        .or_else(|| created_val.as_ref().and_then(|v| v.thread_id.clone()));

    if let Some(text) = instructions {
        let Some(bot_id) = created_bot_id.clone() else {
            client.close().await;
            return CliOutcome::error(
                "protocol_error",
                "host created bot without returning a botId to apply instructions",
            );
        };
        let bot_id_text = bot_id.as_str().to_owned();
        let update_req_id = client.next_id("bot-update");
        let update_frame = ClientFrame::UpdateBot {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            final_confirm: None,
            machine: None,
            tools: None,
            connectors: None,
            req_id: update_req_id.clone(),
            client_request_id: client.next_id("req"),
            bot_id,
            name: None,
            purpose: None,
            face: None,
            default_model_selection: None,
            instructions: Some(text.to_owned()),
            exclude_shared_memory: None,
            capabilities: None,
            approved_fallbacks: None,
            expected_pool_owner: None,
        };
        match client
            .send_command(&update_req_id, &update_frame, COMMAND_TIMEOUT)
            .await
        {
            Ok(Some(val)) => {
                if let Some(updated) = val.bot {
                    bot_profile = Some(*updated);
                }
            }
            Ok(None) => {}
            Err(err) => {
                client.close().await;
                return match err {
                    CliOutcome::Error { code, message } => CliOutcome::Error {
                        code,
                        message: format!(
                            "bot '{bot_id_text}' was created, but setting instructions failed: {message}; retry with `goat2 bot update {bot_id_text} --instructions ...`"
                        ),
                    },
                    other => other,
                };
            }
        }
    }

    if bot_profile.is_none()
        && let Some(ref bot_id) = created_bot_id
        && let Ok(bots) = client.get_bots().await
    {
        bot_profile = bots.into_iter().find(|b| &b.bot_id == bot_id);
    }

    let secrets = client.secrets().to_vec();
    client.close().await;

    let bot_json = match bot_profile {
        Some(bot) => summarize_bot(&bot),
        None => {
            let trimmed_instructions = instructions
                .filter(|t| !t.trim().is_empty())
                .map(str::to_owned);
            json!({
                "botId": created_bot_id.as_ref().map(BotId::as_str),
                "name": trimmed_name,
                "purpose": purpose,
                "role": "member",
                "sessionThreadId": created_thread_id.as_ref().map(|t| t.as_str()),
                "defaultModelSelection": model_selection,
                "instructions": trimmed_instructions,
            })
        }
    };

    let mut payload = json!({ "bot": bot_json });
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}

async fn execute_update(
    data_dir: &Path,
    bot_id: &str,
    name: Option<&str>,
    provider: Option<&str>,
    model: Option<&str>,
    instructions: Option<&str>,
) -> CliOutcome {
    if name.is_none() && provider.is_none() && model.is_none() && instructions.is_none() {
        return CliOutcome::error(
            "invalid_arguments",
            "at least one field (--name, --provider, --model, --instructions) is required",
        );
    }
    if bot_id.trim().is_empty() {
        return CliOutcome::error("invalid_arguments", "bot id must not be empty");
    }
    if name.is_some_and(|n| n.trim().is_empty()) {
        return CliOutcome::error("invalid_arguments", "bot name must not be empty");
    }
    if instructions.is_some_and(|text| text.len() > MAX_BOT_INSTRUCTIONS_BYTES) {
        return CliOutcome::error(
            "invalid_request",
            "bot instructions must fit in 16384 UTF-8 bytes",
        );
    }

    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };

    let default_model_selection = match (provider, model) {
        (None, None) => None,
        (Some(p), Some(m)) => {
            let p_trim = p.trim();
            let m_trim = m.trim();
            if p_trim.is_empty() || m_trim.is_empty() {
                client.close().await;
                return CliOutcome::error(
                    "invalid_arguments",
                    "provider and model must not be empty",
                );
            }
            Some(ModelSelection {
                instance_id: ProviderInstanceId::from(p_trim),
                model: m_trim.to_owned(),
                options: None,
            })
        }
        (Some(p), None) => {
            let p_trim = p.trim();
            if p_trim.is_empty() {
                client.close().await;
                return CliOutcome::error("invalid_arguments", "provider must not be empty");
            }
            let bots = match client.get_bots().await {
                Ok(list) => list,
                Err(err) => {
                    client.close().await;
                    return err;
                }
            };
            let Some(current) = bots.into_iter().find(|b| b.bot_id.as_str() == bot_id) else {
                let secrets = client.secrets().to_vec();
                client.close().await;
                return CliOutcome::error(
                    "bot_not_found",
                    scrub_text(&format!("bot not found: {bot_id}"), &secrets),
                );
            };

            let target_instance = ProviderInstanceId::from(p_trim);
            let resolved_model = if target_instance != current.default_model_selection.instance_id {
                client
                    .get_providers()
                    .await
                    .ok()
                    .and_then(|providers| {
                        providers
                            .iter()
                            .find(|entry| entry.instance_id == target_instance)
                            .and_then(pick_default_model)
                    })
                    .unwrap_or_else(|| current.default_model_selection.model.clone())
            } else {
                current.default_model_selection.model.clone()
            };

            Some(ModelSelection {
                instance_id: target_instance,
                model: resolved_model,
                options: None,
            })
        }
        (None, Some(m)) => {
            let m_trim = m.trim();
            if m_trim.is_empty() {
                client.close().await;
                return CliOutcome::error("invalid_arguments", "model must not be empty");
            }
            let bots = match client.get_bots().await {
                Ok(list) => list,
                Err(err) => {
                    client.close().await;
                    return err;
                }
            };
            let Some(current) = bots.into_iter().find(|b| b.bot_id.as_str() == bot_id) else {
                let secrets = client.secrets().to_vec();
                client.close().await;
                return CliOutcome::error(
                    "bot_not_found",
                    scrub_text(&format!("bot not found: {bot_id}"), &secrets),
                );
            };

            Some(ModelSelection {
                instance_id: current.default_model_selection.instance_id,
                model: m_trim.to_owned(),
                options: None,
            })
        }
    };

    let req_id = client.next_id("bot-update");
    let frame = ClientFrame::UpdateBot {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        final_confirm: None,
        machine: None,
        tools: None,
        connectors: None,
        req_id: req_id.clone(),
        client_request_id: client.next_id("req"),
        bot_id: BotId::from(bot_id),
        name: name.map(|n| n.trim().to_owned()),
        purpose: None,
        face: None,
        default_model_selection,
        instructions: instructions.map(str::to_owned),
        exclude_shared_memory: None,
        capabilities: None,
        approved_fallbacks: None,
        expected_pool_owner: None,
    };

    let res = client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await;
    let secrets = client.secrets().to_vec();
    client.close().await;

    let cmd_value = match res {
        Ok(val) => val,
        Err(err) => return err,
    };

    let mut payload = match cmd_value.and_then(|v| v.bot) {
        Some(updated) => json!({ "bot": summarize_bot(&updated) }),
        None => json!({ "botId": bot_id, "updated": true }),
    };
    crate::control::redact_value(&mut payload, &secrets);
    CliOutcome::Applied(payload)
}
