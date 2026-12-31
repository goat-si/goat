//! Paired browsers that come over Pen. Each stream speaks the protocol of the local port, so a browser proves the same key
//! and gets the same access. A message is its length (4 bytes, big-endian) and its bytes. Length 0 ends the stream, with
//! the close code (2 bytes) after it.

use futures_util::Sink;
use goat2_host_mesh::chrome_relay;
use goat2_host_mesh::phones::NodeInfo;
use goat2_host_peer::pen::pen_node;
use goat2_host_screen::chrome_bridge::ws_bridge::State;
use goat2_mesh::pen::{Delivery, encode_key32};
use tokio::io::{AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::mpsc;

use super::*;

const MAX_RELAYS: usize = 8;

/// Runs until dropped, which ends every session.
pub(super) async fn run(bridge: Arc<WsBridge>, data_dir: PathBuf) {
    bridge.set_route(Err("connecting".into()));
    let (tx, mut streams) = mpsc::channel(MAX_WAITING);
    let on_node = |node: Result<NodeInfo, String>| {
        bridge.set_route(node.and_then(|node| {
            if node.relays.is_empty() {
                return Err("Pen has no relay".into());
            }
            Ok(json!({
                "nodeId": node.node_id,
                "noisePub": encode_key32(&node.noise_pub),
                "relays": &node.relays[..node.relays.len().min(MAX_RELAYS)],
            })
            .to_string())
        }));
    };
    let service = chrome_relay::run(
        pen_node(&data_dir),
        bridge.watch(),
        State::listed,
        on_node,
        tx,
    );
    tokio::pin!(service);
    let waiting = Arc::new(Semaphore::new(MAX_WAITING));
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            () = &mut service => return,
            Some(_) = sessions.join_next() => {}
            Some((id, delivery)) = streams.recv() => {
                if let Ok(place) = waiting.clone().try_acquire_owned() {
                    sessions.spawn(serve(bridge.clone(), id, delivery, place));
                }
            }
        }
    }
}

async fn serve(
    bridge: Arc<WsBridge>,
    id: String,
    delivery: Delivery,
    waiting: OwnedSemaphorePermit,
) {
    let deadline = tokio::time::Instant::now() + OPEN_TIMEOUT;
    let Some(browser) = bridge.browsers().into_iter().find(|b| b.id == id) else {
        return;
    };
    let (rx, tx) = tokio::io::split(delivery.stream);
    let rx = std::io::Cursor::new(delivery.rest).chain(rx);
    let rx = futures_util::stream::unfold(rx, |mut rx| async {
        let len = rx.read_u32().await.ok()? as usize;
        if !(1..=MAX_MESSAGE_BYTES).contains(&len) {
            return None;
        }
        let mut message = vec![0; len];
        rx.read_exact(&mut message).await.ok()?;
        Some((message, rx))
    });
    let (tx, rx) = (Box::pin(messages_to(tx)), Box::pin(rx));
    bridge
        .serve(&browser.extension_id, Some(&id), deadline, waiting, tx, rx)
        .await;
}

/// Takes messages without an error once a write failed: the browser is gone, and reading ends the session.
fn messages_to<W: AsyncWrite + Unpin>(tx: W) -> impl Sink<Outgoing, Error = std::io::Error> {
    futures_util::sink::unfold(Some(tx), |tx, out| async move {
        let Some(mut tx) = tx else {
            return Ok(None);
        };
        let wrote = write(&mut tx, out).await;
        Ok(wrote.is_ok().then_some(tx))
    })
}

async fn write(tx: &mut (impl AsyncWrite + Unpin), out: Outgoing) -> std::io::Result<()> {
    match out {
        Outgoing::Message(message) => {
            let len = (message.len() as u32).to_be_bytes();
            tx.write_all(&[&len[..], &message].concat()).await?;
        }
        Outgoing::Close(why) => {
            let code = (why as u16).to_be_bytes();
            tx.write_all(&[&[0; 4][..], &code].concat()).await?;
            tx.shutdown().await?;
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
#[path = "relay_tests.rs"]
mod tests;
