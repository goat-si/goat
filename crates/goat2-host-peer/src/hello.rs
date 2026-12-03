//! This host's default `mesh_hello` and the check of a peer stream's first frame (a mesh_hello whose
//! protocol range overlaps ours, from the expected machine), with the WebSocket config of peer
//! streams. Moved out of goat2-host's `ws/peer.rs` and `remote_links.rs` (PART_HOT Wave 2 W2-boot);
//! goat2-host re-exports each at its old path.

use futures_util::StreamExt;
use goat2_contracts::{HostFrame, MachineRef};
use tokio_tungstenite::tungstenite::{self, Message};

use crate::peer::{MESH_CAPABILITIES, MESH_MIN_PROTOCOL, MESH_PROTOCOL};

/// This host's default `mesh_hello` (does not advertise `remote_update/1` unless a live
/// transport executor is configured via `hello_for_host` in goat2-host).
pub fn this_hello() -> goat2_contracts::MeshHello {
    goat2_contracts::MeshHello {
        protocol_version: MESH_PROTOCOL,
        min_protocol_version: MESH_MIN_PROTOCOL,
        capabilities: MESH_CAPABILITIES.iter().map(|c| (*c).to_owned()).collect(),
        host_version: goat2_host_kit::build_info::version(),
    }
}

pub fn ws_config() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES))
        .max_frame_size(Some(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES))
}

/// A peer's mesh_hello as the linking host checked it.
#[derive(Debug, Clone, PartialEq)]
pub struct PeerHello {
    pub hello: goat2_contracts::MeshHello,
    pub machine: MachineRef,
}

/// What a peer stream's first frame must be: a mesh_hello whose protocol range overlaps this host's and, when known,
/// whose machine is the expected device id (the binding table decides that before the link is attached).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HelloCheck {
    pub expect_device: Option<String>,
}

/// Why a peer's hello refused the link.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HelloError {
    #[error("no mesh_hello within the wait")]
    Missing,
    #[error("the first frame was not mesh_hello")]
    NotFirst,
    #[error("no protocol version in common")]
    Version,
    #[error("the peer named another machine than the one bound to its Pen node")]
    Identity,
}

/// Reads and checks a peer stream's first frame (contract HostFrame::MeshHello): within MESH_HELLO_WAIT_SECS, a
/// mesh_hello, protocol ranges overlapping, the expected machine when one is known.
pub async fn read_hello<S>(
    socket: &mut tokio_tungstenite::WebSocketStream<S>,
    check: &HelloCheck,
) -> Result<PeerHello, HelloError>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    // one deadline for the whole wait: a peer that only pings never holds it open (lane E P2 on 57cd487b04)
    let until = tokio::time::Instant::now()
        + std::time::Duration::from_secs(goat2_contracts::limits::MESH_HELLO_WAIT_SECS);
    let first = loop {
        match tokio::time::timeout_at(until, socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => break text,
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            Ok(_) | Err(_) => return Err(HelloError::Missing),
        }
    };
    let Ok(HostFrame::MeshHello { hello, machine }) = serde_json::from_str::<HostFrame>(&first)
    else {
        return Err(HelloError::NotFirst);
    };
    let ours = crate::ws::peer::MESH_MIN_PROTOCOL..=crate::ws::peer::MESH_PROTOCOL;
    let theirs = hello.min_protocol_version..=hello.protocol_version;
    if ours.start() > theirs.end() || theirs.start() > ours.end() {
        return Err(HelloError::Version);
    }
    if check
        .expect_device
        .as_ref()
        .is_some_and(|device| *device != machine.node_id)
    {
        return Err(HelloError::Identity);
    }
    Ok(PeerHello { hello, machine })
}
