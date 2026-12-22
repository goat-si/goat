//! Op webhook.attach: one host on this machine takes the webhook deliveries of every relay that offers them, and asks
//! those relays for its routes, until it closes the connection. The control socket admits only this user's processes; a
//! second host is refused while one is attached.

use std::sync::Arc;

use goat2_pen_net::uplink::serve_attached;
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::webhook::ATTACHED_LINE;

use super::Links;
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
            let timeout = parts.writer.timeout();
            let (reader, writer) = (parts.reader.inner(), parts.writer.inner());
            tokio::select! {
                _ = serve_attached(events, commands, reader, writer, timeout) => {}
                _ = stop.stopped() => {}
            }
        })
    })
}
