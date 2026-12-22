//! Op webhook.attach: one host on this machine takes the webhook deliveries of every relay that offers them, and asks
//! those relays for its routes, until it closes the connection. The control socket admits only this user's processes; a
//! second host is refused while one is attached.

use std::io;
use std::sync::Arc;

use goat2_pen_net::uplink::{HostCommands, HostEvents};
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::webhook::{ATTACHED_LINE, HostCommand, attach_len, encode_attach};
use tokio::io::AsyncReadExt as _;

use super::Links;
use crate::control::conn::{ConnReader, ConnWriter};
use crate::control::registry::{OpCall, OpFuture, OpHandler};

pub(super) fn handler(links: Arc<Links>) -> Arc<dyn OpHandler> {
    Arc::new(move |call: OpCall| -> OpFuture {
        let links = Arc::clone(&links);
        Box::pin(async move {
            let OpCall { core, mut conn, .. } = call;
            let Some((events, commands)) = links.webhooks().attach() else {
                let line = error_line("another host already takes this node's webhooks");
                let _ = conn.write(&line).await;
                return;
            };
            // The parts keep the control slot until the host leaves.
            let mut parts = conn.into_parts();
            if parts.writer.write(ATTACHED_LINE).await.is_err() {
                return;
            }
            let mut stop = core.stop_signal();
            tokio::select! {
                _ = tell(&mut parts.writer, events) => {}
                _ = hear(&mut parts.reader, &commands) => {}
                _ = stop.stopped() => {}
            }
        })
    })
}

async fn tell(writer: &mut ConnWriter, mut events: HostEvents) -> io::Result<()> {
    while let Some(event) = events.next().await {
        let bytes = encode_attach(&event).ok_or(io::ErrorKind::InvalidData)?;
        writer.write(&bytes).await?;
    }
    Ok(())
}

async fn hear(reader: &mut ConnReader, commands: &HostCommands) -> io::Result<()> {
    loop {
        let mut header = [0; 4];
        reader.inner().read_exact(&mut header).await?;
        let len = attach_len(header).ok_or(io::ErrorKind::InvalidData)?;
        let mut body = vec![0; len];
        reader.inner().read_exact(&mut body).await?;
        let command: HostCommand = serde_json::from_slice(&body)?;
        if !commands.send(command) {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}
