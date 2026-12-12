use super::*;

struct RelayHost(Arc<Fake>);

#[async_trait::async_trait]
impl WsHost for RelayHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_attention(self.0.as_ref()) }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> { WsHost::watch_host_status(self.0.as_ref()) }

    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> { WsHost::watch_settings(self.0.as_ref()) }

    fn watch_project_clones(&self) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> { WsHost::watch_project_clones(self.0.as_ref()) }

    fn watch_projects(&self) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> { WsHost::watch_projects(self.0.as_ref()) }

    fn relay_telemetry(&self) -> Option<goat2_fleet::RelayTrafficCounters> {
        Some(goat2_fleet::RelayTrafficCounters { bytes_in: 42, ..Default::default() })
    }
    fn ui_token(&self) -> String { self.0.ui_token() }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> { self.0.store() }
    fn bots(&self) -> Vec<crate::api::BotProfile> { self.0.bots() }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> { self.0.watch_cards() }
    fn watch_thread(&self, id: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<crate::api::StreamingItem>) { self.0.watch_thread(id) }
    fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> std::collections::HashSet<u64> { self.0.live_streams(id, streams) }
    fn running_items(&self, id: &ThreadId) -> Vec<Arc<TurnItem>> { self.0.running_items(id) }
    fn item_is_running(&self, id: &ThreadId, item: &Arc<TurnItem>) -> bool { self.0.item_is_running(id, item) }
    async fn command(&self, command: crate::api::Command) -> crate::api::CommandReply { self.0.command(command).await }
    fn this_machine(&self) -> Option<MachineRef> { self.0.this_machine() }
}

#[tokio::test]
async fn peer_host_status_includes_relay_telemetry() {
    let (_dir, inner, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(rx, peer_router(Arc::new(RelayHost(inner)), access, WsOptions::default())));
    let mut ws = dial(&tx, "p", crate::ws::peer::PEER_HOST_STATUS_PATH).await.unwrap();
    let status = next_frame(&mut ws).await.unwrap();
    assert_eq!(status["relayTelemetry"]["bytesIn"], 42);
}

#[tokio::test]
async fn peer_mux_status_includes_relay_telemetry() {
    let (_dir, inner, _url) = setup().await;
    let access = PeerAccess::new("self");
    access.set_members(members(&["p"]));
    let (tx, rx) = mpsc::channel(8);
    tokio::spawn(serve_peers(rx, peer_router(Arc::new(RelayHost(inner)), access, WsOptions::default())));
    let mut ws = dial(&tx, "p", crate::ws::peer::PEER_MUX_PATH).await.unwrap();
    let request = crate::ws::peer::PeerMuxRequest { req_id: "1".into(), op: crate::ws::peer::PeerMuxOp::HostStatus };
    ws.send(ClientMessage::Text(serde_json::to_string(&request).unwrap().into())).await.unwrap();
    let response = next_frame(&mut ws).await.unwrap();
    assert_eq!(response["status"]["relayTelemetry"]["bytesIn"], 42);
}
