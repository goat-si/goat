//! Sending the Pool main bot's replica to another desktop (`pool_replica_push`, W2-Pool Step 4;
//! the receiver is `bot::pool_sync::receive`).

use super::*;
use crate::bot::pool_sync::PushError;
use goat2_contracts::pool_replica::{PoolReplica, PoolReplicaAck};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;

/// Whether the bot's conversation may hold Google Workspace data.
fn holds_workspace_data(host: &Host, replica: &PoolReplica) -> bool {
    WsHost::bots(host).iter().any(|bot| {
        bot.bot_id.as_str() == replica.bot_id && host.keeps_workspace_data(&bot.session_thread_id)
    })
}

/// The copy for a machine that does not know what the conversation holds: neither the conversation
/// nor the notes. That machine keeps the notes it has.
fn without_text(replica: &PoolReplica) -> PoolReplica {
    PoolReplica {
        omitted_messages: (replica.omitted_messages)
            .saturating_add(u32::try_from(replica.conversation.len()).unwrap_or(u32::MAX)),
        conversation: Vec::new(),
        memory: None,
        memory_rev: None,
        memory_omitted: true,
        ..replica.clone()
    }
}

/// Pushes `replica` to one Pen member (by its device id), within `wait` from dial to answer.
pub(crate) async fn pool_replica_push_rpc(
    host: &Host,
    device_id: &str,
    replica: &PoolReplica,
    wait: Duration,
) -> Result<PoolReplicaAck, PushError> {
    let one_line = goat2_host_service::service::opencodex_child_sync::one_line;
    let ask = async {
        let mut client =
            match open_and_handshake_peer_rpc(host.inner.mesh.remote_dispatch(), device_id).await {
                Ok(client) => client,
                Err(SurfaceResult::Error { error }) => {
                    return Err(PushError::Unreachable(one_line(&error.message)));
                }
                Err(_) => {
                    return Err(PushError::Unreachable(
                        "no answer to the handshake".to_owned(),
                    ));
                }
            };
        if client.peer_device_id != device_id {
            return Err(PushError::Unreachable(
                "the machine's identity changed".to_owned(),
            ));
        }
        let bare = holds_workspace_data(host, replica).then(|| without_text(replica));
        let replica = bare.as_ref().unwrap_or(replica);
        let body = PeerRpcBody::pool_replica_push(replica, &client.capabilities)
            .ok_or(PushError::TooOld)?;
        client.deadline = client.deadline.max(tokio::time::Instant::now() + wait);
        match send_peer_rpc(client, body).await {
            Ok((response, _, _)) if response.ok => response
                .value
                .and_then(|v| serde_json::from_value::<PoolReplicaAck>(v).ok())
                .ok_or_else(|| {
                    PushError::Unreachable(
                        "it answered something this machine cannot read".to_owned(),
                    )
                }),
            Ok((response, _, _)) => Err(match response.error {
                Some(error) => PushError::Refused {
                    reason: error.reason,
                    message: one_line(&error.message),
                    retryable: error.retryable,
                },
                None => PushError::Refused {
                    reason: "refused".to_owned(),
                    message: "no reason".to_owned(),
                    retryable: true,
                },
            }),
            Err(SurfaceResult::Error { error }) => {
                Err(PushError::Unreachable(one_line(&error.message)))
            }
            Err(_) => Err(PushError::Unreachable("the answer was lost".to_owned())),
        }
    };
    tokio::time::timeout(wait, ask)
        .await
        .unwrap_or_else(|_| Err(PushError::Unreachable("no answer in time".to_owned())))
}

#[cfg(test)]
#[test]
fn a_copy_without_text_keeps_the_receivers_notes() {
    let replica: PoolReplica = serde_json::from_value(json!({
        "v": 1, "botId": "goat", "machine": "m", "fence": 1, "seq": 1, "omittedMessages": 2,
        "profile": {"name": "GOAT"}, "memory": "words of a mail", "memoryRev": "r"
    }))
    .unwrap();
    let copy = without_text(&replica);
    assert!(!serde_json::to_string(&copy).unwrap().contains("words"));
    assert!(copy.memory_omitted && copy.memory_rev.is_none());
    assert_eq!((copy.omitted_messages, &copy.bot_id), (2, &replica.bot_id));
}
