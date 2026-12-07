//! The Pen card source: card connections and dialing a peer path.

use super::*;

/// Active card stream wrapper that reports disconnect immediately on drop.
pub struct PenCardConn {
    inner: WsConn<PeerIo>,
    pen_links: Weak<PenLinks>,
    pen_node_id: String,
    link_gen: u64,
    conn_gen: u64,
    /// Records the session's path once the pipe's path line is read; ends with the connection.
    path_task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for PenCardConn {
    fn drop(&mut self) {
        if let Some(task) = self.path_task.take() {
            task.abort();
        }
        if let Some(links) = self.pen_links.upgrade() {
            links.on_link_disconnected(&self.pen_node_id, self.link_gen, self.conn_gen);
        }
    }
}

impl CardConn for PenCardConn {
    async fn next(&mut self) -> Option<SourceFrame> {
        self.inner.next().await
    }
}

impl CardSource for PenCardSource {
    type Conn = PenCardConn;

    fn link_status_changed(&self, status: MachineLinkStatus) {
        if let Some(links) = self.pen_links.upgrade() {
            let changed = {
                let mut members = links.members.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(m) = members.get_mut(&self.target.node_id) {
                    if m.link_gen == self.link_gen
                        && links.bindings.node_of(&self.device).as_deref()
                            == Some(&self.target.node_id)
                        && links.machine_enabled(&self.device) == Some(true)
                        && m.link_status.as_ref() != Some(&status)
                    {
                        m.link_status = Some(status);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            };
            if changed {
                links.notify_change();
            }
        }
    }

    async fn open(
        &mut self,
        after: Option<(goat2_contracts::Epoch, u64)>,
    ) -> Result<Self::Conn, LinkError> {
        let (mut socket, path) =
            match dial_path_with(&self.transport, &self.target, PEER_CARDS_PATH).await {
                Ok(s) => s,
                Err(err) => {
                    if let Some(links) = self.pen_links.upgrade() {
                        links.on_card_unreachable(
                            &self.target.node_id,
                            &self.device,
                            self.link_gen,
                        );
                    }
                    return Err(err);
                }
            };
        let check = HelloCheck {
            expect_device: Some(self.device.clone()),
        };
        match read_hello(&mut socket, &check).await {
            Ok(hello) => {
                let conn = match start_cards(socket, after).await {
                    Ok(c) => c,
                    Err(err) => {
                        if let Some(links) = self.pen_links.upgrade() {
                            links.on_card_unreachable(
                                &self.target.node_id,
                                &self.device,
                                self.link_gen,
                            );
                        }
                        return Err(err);
                    }
                };
                let Some(links) = self.pen_links.upgrade() else {
                    return Err(LinkError::Refused);
                };
                let Some(conn_gen) = links.on_link_connected(
                    &self.target.node_id,
                    &self.device,
                    self.link_gen,
                    hello,
                ) else {
                    return Err(LinkError::Refused);
                };
                let path_task = path.map(|mut path| {
                    let weak = self.pen_links.clone();
                    let node = self.target.node_id.clone();
                    let link_gen = self.link_gen;
                    tokio::spawn(async move {
                        let Ok(seen) = path.wait_for(Option::is_some).await else {
                            return; // no path line (Pen older than 1.9): the path stays unknown
                        };
                        let Some(seen) = seen.clone() else {
                            return;
                        };
                        if let Some(links) = weak.upgrade() {
                            links.on_link_path(&node, link_gen, conn_gen, &seen);
                        }
                    })
                });
                Ok(PenCardConn {
                    inner: conn,
                    pen_links: self.pen_links.clone(),
                    pen_node_id: self.target.node_id.clone(),
                    link_gen: self.link_gen,
                    conn_gen,
                    path_task,
                })
            }
            Err(HelloError::Identity) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_identity_refused(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(HelloError::Version) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_version_mismatch(
                        &self.target.node_id,
                        &self.device,
                        self.link_gen,
                    );
                }
                Err(LinkError::Refused)
            }
            Err(_) => {
                if let Some(links) = self.pen_links.upgrade() {
                    links.on_card_unreachable(&self.target.node_id, &self.device, self.link_gen);
                }
                Err(LinkError::Refused)
            }
        }
    }
}

pub(super) async fn dial_path(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    let stream = transport.open(target.clone()).await?;
    upgrade(stream, path).await
}

/// As [dial_path], with the path the stream's session won when the transport can tell.
pub(super) async fn dial_path_with(
    transport: &Arc<dyn PeerTransport>,
    target: &ServiceTarget,
    path: &str,
) -> Result<
    (
        tokio_tungstenite::WebSocketStream<PeerIo>,
        Option<PathWatch>,
    ),
    LinkError,
> {
    let (stream, session_path) = transport.open_with_path(target.clone()).await?;
    Ok((upgrade(stream, path).await?, session_path))
}

pub(super) async fn upgrade(
    stream: PeerIo,
    path: &str,
) -> Result<tokio_tungstenite::WebSocketStream<PeerIo>, LinkError> {
    tokio_tungstenite::client_async_with_config(
        format!("ws://goat2{path}"),
        stream,
        Some(crate::remote_links::ws_config()),
    )
    .await
    .map(|(s, _)| s)
    .map_err(|_| LinkError::Refused)
}
