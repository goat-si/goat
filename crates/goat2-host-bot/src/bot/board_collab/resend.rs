//! A message to a bot on another machine that did not arrive, or may not have: a person can send it once more, under its
//! own key, so a machine that has it already keeps one. The ledger holds no message text, so the text is kept in a file
//! of its own for as long as that is possible.

use std::path::{Path, PathBuf};

use goat2_contracts::{BotExchangeReasonKnown, InputMode, RunId, ThreadId};
use goat2_host_core::mcp::remote_dispatch::{
    caller_brain_stamp, open_and_handshake_peer_rpc, remote_send_ceiling,
};
use goat2_host_peer::client::send_peer_rpc_releasing;
use goat2_host_peer::peer::MESH_CAP_BOT_EXCHANGE;
use goat2_host_peer::rpc::PeerRpcBody;
use serde::{Deserialize, Serialize};

use super::*;
use crate::api::{Caller, CommandError, Reason, SurfaceError, SurfaceResult, command_error};
use crate::bot::capabilities;

/// Under the data folder, one file per message.
pub const KEPT_FOLDER: &str = "bot-exchange-text";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Kept {
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mode: Option<InputMode>,
}

fn kept_path(host: &Host, delivery: &str) -> PathBuf {
    (host.options().data_dir.join(KEPT_FOLDER)).join(cards::leg_id(delivery))
}

/// Only the owner of the data folder can read it.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let folder = path.parent().ok_or(std::io::ErrorKind::NotFound)?;
    let mut make = std::fs::DirBuilder::new();
    make.recursive(true);
    let tmp = path.with_extension(crate::util::new_id("w"));
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
        make.mode(0o700);
        open.mode(0o600);
    }
    make.create(folder)?;
    (open.open(&tmp))
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| std::fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
}

/// Keeps what is needed to send \x60delivery\x60 again. Text that can hold a secret or private connector content is not kept.
pub fn keep_text(
    host: &Host,
    from: &ThreadId,
    delivery: &str,
    text: &str,
    mode: Option<&InputMode>,
) {
    if host.holds_private_output(from) || goat2_secret_redaction::redact_text(text) != text {
        return;
    }
    let kept = Kept {
        text: text.to_owned(),
        mode: mode.cloned(),
    };
    let written = (serde_json::to_vec(&kept).map_err(std::io::Error::other))
        .and_then(|bytes| write_private(&kept_path(host, delivery), &bytes));
    if let Err(err) = written {
        tracing::warn!(target: "goat2_host_core::bot::board_collab", %err, "the text of an unsent bot message was not kept; it cannot be sent again from its card");
    }
}

/// Whether the cause of \x60reason\x60 can go away and the text is still there.
pub(super) fn can_resend(host: &Host, delivery: &str, reason: BotExchangeReasonKnown) -> bool {
    use BotExchangeReasonKnown::{BotUnavailable, DeliveryUnknown, MachineOffline};
    matches!(reason, MachineOffline | BotUnavailable | DeliveryUnknown)
        && kept_path(host, delivery).exists()
}

/// Deletes every kept text that no card offers to send any more.
pub(super) fn sweep(host: &Host) {
    let folder = host.options().data_dir.join(KEPT_FOLDER);
    let Ok(files) = std::fs::read_dir(&folder) else {
        return;
    };
    let offered: BTreeSet<String> = with_flows(host, |f| {
        let open = f.ledger.flows.iter().filter(|f| f.stopped_at_ms.is_none());
        let offered = open.flat_map(|flow| {
            let lost = flow
                .hops
                .iter()
                .filter(|h| h.answered.is_none() && h.input.is_none() && h.machine.is_some());
            (lost.map(|h| (&h.delivery, h.from_thread.as_ref())))
                .chain(
                    flow.refused
                        .iter()
                        .map(|r| (&r.delivery, Some(&r.from_thread))),
                )
                .filter(|(_, from)| from.is_some_and(|t| host.store().card(t).is_some()))
                .map(|(delivery, _)| cards::leg_id(delivery))
                .collect::<Vec<_>>()
        });
        (false, offered.collect())
    })
    .0;
    for file in files.flatten() {
        if !(file.file_name().to_str()).is_some_and(|name| offered.contains(name)) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Why a message surely did not reach its thread on another machine, from the answer to it.
pub fn unsent_reason(error: &SurfaceError) -> Option<BotExchangeReasonKnown> {
    use crate::api::ErrorCode;
    use BotExchangeReasonKnown as Why;
    Some(match (error.reason.as_str(), &error.code) {
        ("hop_limit", _) => Why::HopLimit,
        ("request_limit", _) => Why::RequestLimit,
        ("ring", _) => Why::Ring,
        ("crossed", _) => Why::Crossed,
        ("external_boundary", _) => Why::ExternalBoundary,
        ("remote_outdated", _) => Why::RemoteOutdated,
        ("peer_unreachable", _) => Why::MachineOffline,
        ("exchange_stopped", _) => return None,
        ("not_allowed", _) | (_, ErrorCode::NotFound) => Why::BotUnavailable,
        (_, ErrorCode::PermissionDenied) => Why::Permission,
        _ => return None,
    })
}

/// What of a request is needed to send it again.
struct Unsent {
    delivery: String,
    at: Cursor,
    from_thread: ThreadId,
    from_run: Option<RunId>,
    to_thread: ThreadId,
    node: String,
    about: About,
}

fn unsent(flow: &Flow, leg: &str) -> Option<Unsent> {
    let refused = flow.refused.iter().find_map(|r| {
        let node = r.machine.as_ref()?.node.clone();
        (cards::leg_id(&r.delivery) == leg).then(|| Unsent {
            delivery: r.delivery.clone(),
            at: r.at.clone(),
            from_thread: r.from_thread.clone(),
            from_run: r.from_run.clone(),
            to_thread: r.to_thread.clone(),
            node,
            about: r.about.clone(),
        })
    });
    refused.or_else(|| {
        let hop = flow
            .hops
            .iter()
            .find(|h| cards::leg_id(&h.delivery) == leg)?;
        Some(Unsent {
            delivery: hop.delivery.clone(),
            at: Cursor {
                flow: flow.id.clone(),
                hop: hop.hop.saturating_sub(1),
                parent: hop.parent.clone(),
            },
            from_thread: hop.from_thread.clone()?,
            from_run: hop.from_run.clone(),
            to_thread: hop.to_thread.clone(),
            node: hop.machine.as_ref()?.node.clone(),
            about: hop.about.clone(),
        })
    })
}

fn refused(result: SurfaceResult) -> CommandError {
    match result {
        SurfaceResult::Error { error } => CommandError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: None,
        },
        _ => command_error(Reason::NotAvailable, "The message was not sent."),
    }
}

/// Who sends: the thread as it is now. What it may do is checked as for a message it sends itself.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
fn sender(host: &Host, item: &Unsent) -> Result<Caller, CommandError> {
    let no = |why: &str| Err(command_error(Reason::NotAllowed, why));
    let Some(card) = host.store().card(&item.from_thread) else {
        return no("The conversation that sent this message is gone.");
    };
    if card.archived_at.is_some() {
        return no("The conversation that sent this message is archived.");
    }
    if host.is_thread_in_plan_mode(&card.id) {
        return no("The bot is in Plan mode and sends nothing to other bots.");
    }
    if owning_bot(host, &card.id).is_some_and(|b| b.tools.is_some() || b.connectors.is_some()) {
        return no(
            "This bot's external tools are limited, and this machine cannot check the limits on another one.",
        );
    }
    Ok(Caller {
        thread_id: card.id.clone(),
        run_id: item
            .from_run
            .clone()
            .unwrap_or_else(|| RunId::new("resend")),
        process_generation: 0,
        kind: card.kind,
    })
}

/// A person sends the request \x60leg\x60 of the exchange \x60flow\x60 once more.
pub(super) async fn resend(host: &Host, flow: &Flow, leg: &str) -> Result<(), CommandError> {
    let gone = || command_error(Reason::NotAvailable, "This message cannot be sent again.");
    let item = unsent(flow, leg).ok_or_else(gone)?;
    let kept: Kept = (std::fs::read(kept_path(host, &item.delivery)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(gone)?;
    let key = (item.delivery.split_once(":send:")).map_or(item.delivery.as_str(), |(_, key)| key);
    let caller = sender(host, &item)?;
    let ceiling = remote_send_ceiling(host, &caller).map_err(refused)?;
    let mut client = open_and_handshake_peer_rpc(&host.remote_dispatch(), &item.node)
        .await
        .map_err(refused)?;
    if !client.supports_send_mode {
        return Err(refused(surface(&Refusal::RemoteOutdated {
            name: client.peer_name.clone(),
        })));
    }
    let stamp = caller_brain_stamp(host, &caller).map_err(refused)?;
    client.stamp(stamp).await.map_err(refused)?;
    let to = RemoteTarget {
        node: &client.peer_node_id,
        machine: &client.peer_name,
        thread: &item.to_thread,
        keeps_count: client.supports(MESH_CAP_BOT_EXCHANGE),
    };
    let (mut prepared, exchange) = remote::prepare_again(
        host,
        (&item.from_thread, item.from_run.as_ref()),
        &item.at,
        &to,
        &item.delivery,
        &item.about,
    )
    .map_err(|refusal| refused(surface(&refusal)))?;
    // The dial can take a while: what the thread may do can have changed.
    let caller = sender(host, &item)?;
    if remote_send_ceiling(host, &caller).map_err(refused)? != ceiling {
        return Err(command_error(
            Reason::NotAllowed,
            "The access of this bot has just changed.",
        ));
    }
    let fence = capabilities::remote_cross_thread_write_fence(
        host,
        &caller,
        true,
        "cross_context_capability_denied",
        "A restricted context cannot verify a remote recipient's capability ceiling.",
    )
    .await
    .map_err(refused)?;
    let body = PeerRpcBody::SendThread {
        caller_thread_id: item.from_thread.clone(),
        caller_runtime_mode: Some(ceiling),
        thread_id: item.to_thread.clone(),
        text: kept.text,
        mode: crate::core::actor::agent_send_mode(kept.mode),
        client_request_id: Some(key.to_owned()),
        reply_to: None,
        // The run that wrote it is over, so nobody can vouch for it.
        inside_origin: false,
        grant: None,
        attachments: Vec::new(),
        exchange: exchange.map(Box::new),
    };
    prepared.leaves();
    let answer = send_peer_rpc_releasing(client, body, fence).await;
    let lost = || {
        command_error(
            Reason::NotAvailable,
            "The other machine did not confirm the message, so it may have arrived.",
        )
    };
    // Dropped without a receipt, the request stays one that may have arrived.
    let (response, ..) = answer.map_err(|_| lost())?;
    if !response.ok && response.error.is_some() {
        let answer = response.into_surface();
        if let SurfaceResult::Error { error } = &answer {
            prepared.refused_there(error);
        }
        return Err(refused(answer));
    }
    let input = (response.value.as_ref())
        .and_then(|v| v["inputId"].as_str())
        .ok_or_else(lost)?;
    prepared.sent(&InputId::new(input));
    Ok(())
}
