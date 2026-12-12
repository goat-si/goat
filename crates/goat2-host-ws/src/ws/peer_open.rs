//! Open a capability-gated peer stream to a bound machine with one dial.
//!
//! Each peer stream is a goat2-pen pipe, a relay session and a Noise handshake (about 0.8 s over the relay, then
//! about 0.25 s for the WebSocket upgrade; scripts/remote-open-probe.py, 2026-12-04). The stream's own mesh_hello
//! names the owner's capabilities, so the success path needs no separate capability probe. Only a refused
//! upgrade (an older owner has no such route) pays for a /mesh/cards dial that tells "update that machine" from
//! "unreachable".
use crate::mcp::remote_dispatch::PeerDialer;
use crate::remote_links::{HelloCheck, PeerHello, read_hello, ws_config};
use crate::ws::peer::{PEER_CARDS_PATH, PeerIo};
use goat2_contracts::MachineRef;
use goat2_mesh::pen::{PathWatch, PenPath};
use tokio_tungstenite::{WebSocketStream, tungstenite};

/// Why no capable stream opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenRefusal {
    /// Offline, not bound to exactly this device, refused, or no hello.
    Unreachable,
    /// The owner answers but runs a GOAT 2 without the capability.
    Outdated,
}

enum Failed {
    /// The owner answered the upgrade with an HTTP status (an older host has no such route).
    Upgrade,
    Other,
}

/// An open stream whose owner's hello advertised the asked capability.
pub(super) struct CapableStream {
    pub socket: WebSocketStream<PeerIo>,
    pub hello: PeerHello,
    /// The Pen node the stream was opened to (the device's binding at dial time).
    pub peer_node_id: String,
    /// The Pen path the stream's session won, when the dialer can tell (P15-9: a relayed view moves to direct).
    pub path: Option<PathWatch>,
}

async fn open(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
) -> Result<CapableStream, Failed> {
    let (opened, session_path) = dialer
        .open_rpc_stream_with_path(&machine.node_id)
        .await
        .map_err(|_| Failed::Other)?;
    upgrade(opened, session_path, machine, path).await
}

/// Upgrades an opened peer stream to `path` and reads its hello for exactly `machine`.
async fn upgrade(
    opened: crate::mcp::remote_dispatch::OpenedPeerStream,
    session_path: Option<PathWatch>,
    machine: &MachineRef,
    path: &str,
) -> Result<CapableStream, Failed> {
    // A peer must already be bound to exactly this device; never bind from a request or hello.
    if opened.expect_device.as_deref() != Some(machine.node_id.as_str()) {
        return Err(Failed::Other);
    }
    let (mut socket, _) = tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        opened.stream,
        Some(ws_config()),
    )
    .await
    .map_err(|e| match e {
        tungstenite::Error::Http(_) => Failed::Upgrade,
        _ => Failed::Other,
    })?;
    let hello = read_hello(
        &mut socket,
        &HelloCheck {
            expect_device: opened.expect_device,
        },
    )
    .await
    .map_err(|_| Failed::Other)?;
    Ok(CapableStream {
        socket,
        hello,
        peer_node_id: opened.peer_node_id,
        path: session_path,
    })
}

fn advertises(hello: &PeerHello, capability: &str) -> bool {
    hello.hello.capabilities.iter().any(|c| c == capability)
}

/// Opens `path` on `machine` over a direct LAN or Tailscale path only (P15-9), for a view that runs through a relay:
/// None unless the dialer confirms a direct path, the stream upgrades, its hello names exactly this machine and it
/// advertises `capability`.
pub(super) async fn open_direct_capable(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
    capability: &str,
) -> Option<CapableStream> {
    let (opened, session_path) = dialer.open_rpc_stream_direct(&machine.node_id).await?;
    if !matches!(*session_path.borrow(), Some(PenPath::Direct(_))) {
        return None;
    }
    let stream = upgrade(opened, Some(session_path), machine, path)
        .await
        .ok()?;
    advertises(&stream.hello, capability).then_some(stream)
}

/// Opens `path` on `machine` and checks that its hello advertises `capability`.
pub(super) async fn open_capable(
    dialer: &dyn PeerDialer,
    machine: &MachineRef,
    path: &str,
    capability: &str,
) -> Result<CapableStream, OpenRefusal> {
    match open(dialer, machine, path).await {
        Ok(opened) if advertises(&opened.hello, capability) => Ok(opened),
        Ok(_) => Err(OpenRefusal::Outdated),
        Err(Failed::Other) => Err(OpenRefusal::Unreachable),
        // The established cards endpoint still says whether an update is needed.
        Err(Failed::Upgrade) => match open(dialer, machine, PEER_CARDS_PATH).await {
            Ok(cards) if !advertises(&cards.hello, capability) => Err(OpenRefusal::Outdated),
            _ => Err(OpenRefusal::Unreachable),
        },
    }
}
