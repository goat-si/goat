//! A member's `tcp` stream: dial the port on this machine's loopback within 10 s and splice the session's stream
//! records into it, counting the stream bytes into the traffic window as they pass (`serveTCP`, `meterAccepted`).
//!
//! A port nobody listens on closes the session 4404. When the peer's stream stops short of its FIN, the local socket is
//! reset (linger 0, and the write half is forgotten so no FIN goes out before the reset) so the service reads a reset,
//! not a clean end; a stream delivered up to its FIN ends normally.
//!
//! Owner: lane P2-D (sessions). Ports `pen/internal/daemon/accept.go:249-264` and `traffic.go:105-113`.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_net::conn::{Link, close_code};
use goat2_pen_net::splice::{SpliceError, splice};
use goat2_pen_net::traffic::Metered;
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use super::secure::Secure;
use super::traffic::TrafficBook;
use crate::runtime::Core;

/// How long the local dial may take (`accept.go:252`).
pub const TCP_DIAL_TIMEOUT: Duration = Duration::from_secs(10);

async fn spliced(
    link: &dyn Link,
    rd: &mut OwnedReadHalf,
    wr: &mut OwnedWriteHalf,
) -> Result<(), SpliceError> {
    splice(link, rd, wr, true).await
}

/// Serves `port` to `session`, which arrived over `relay`.
pub(crate) async fn serve_tcp(
    core: &Arc<Core>,
    traffic: &Arc<TrafficBook>,
    session: Arc<Secure>,
    port: u16,
    relay: &str,
) {
    let conn = match tokio::time::timeout(TCP_DIAL_TIMEOUT, TcpStream::connect(("127.0.0.1", port)))
        .await
    {
        Ok(Ok(c)) => c,
        _ => {
            session.close(close_code::OFFLINE).await;
            return;
        }
    };
    let (mut rd, mut wr) = conn.into_split();
    let member = core
        .view()
        .member_by_noise(&session.remote_b64())
        .map(|m| m.node_id.clone());
    let res = match member {
        Some(node) => {
            let (book, path) = (Arc::clone(traffic), relay.to_owned());
            let metered = Metered::new(
                Arc::clone(&session),
                Arc::new(move |i, o| {
                    let _ = book.add(&node, &path, i, o);
                }),
            );
            let r = spliced(&metered, &mut rd, &mut wr).await;
            // A send that completed as the splice ended is counted once its call returns.
            metered.settle().await;
            r
        }
        None => spliced(&*session, &mut rd, &mut wr).await,
    };
    if let Err(e) = res
        && !e.delivered
    {
        // Dropping the write half would shut it down (a FIN) before the reset; forget it, so the read half's drop
        // closes the socket once, with the reset.
        let _ = socket2::SockRef::from(rd.as_ref()).set_linger(Some(Duration::ZERO));
        wr.forget();
    }
}
