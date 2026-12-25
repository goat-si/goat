//! An outside client's launch on another machine: the peer gets the launch frame it always got, and this host alone
//! knows the thread's job.

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{Epoch, ExternalJobId, HostFrame, MeshHello, ThreadCard};
use goat2_host::auth::{ACTIVE_OUTSIDE_CLIENT, ClientTokenMode, CreateClientTokenRequest};
use goat2_host::mcp::remote_dispatch::PeerRpcResponse;
use goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH;
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::*;

/// The launch fields of a `remote_dispatch/1` peer that refuses any other.
const LAUNCH_FIELDS: [&str; 18] = [
    "op",
    "callerThreadId",
    "callerRuntimeMode",
    "correlationId",
    "workKind",
    "title",
    "projectId",
    "cwd",
    "scratch",
    "modelSelection",
    "fallbackModelSelection",
    "runtimeMode",
    "workspaceStrategy",
    "message",
    "notifyOnCompletion",
    "reportDelivery",
    "clientRequestId",
    "modelSelector",
];

struct OldPeer(Arc<Mutex<Vec<Value>>>);

#[async_trait]
impl PeerDialer for OldPeer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let seen = self.0.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec!["cards".into(), MESH_CAP_REMOTE_DISPATCH.into()],
                    host_version: "0.0.0-old".into(),
                },
                machine: serde_json::from_value(json!({"nodeId": "peer-old", "name": "Old Mac"}))
                    .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let Some(Ok(Message::Text(raw))) = ws.next().await else {
                return;
            };
            let request: Value = serde_json::from_str(&raw).unwrap();
            let answer = PeerRpcResponse {
                req_id: request["reqId"].as_str().unwrap().to_owned(),
                ok: true,
                value: Some(json!({
                    "threadId": "thr_on_old",
                    "report": {"correlationId": request["body"]["correlationId"]},
                })),
                error: None,
            };
            seen.lock().unwrap().push(request);
            ws.send(Message::Text(
                serde_json::to_string(&answer).unwrap().into(),
            ))
            .await
            .unwrap();
            let _ = ws.close(None).await;
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-old".into(),
            peer_name: host.to_owned(),
            expect_device: Some("peer-old".into()),
        })
    }
}

#[tokio::test]
async fn an_old_peer_gets_the_same_launch_and_only_this_host_knows_the_job() {
    let peer_a = make_peer("peer-a", &["peer-a", "peer-old"], manual_script()).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    peer_a.host.set_peer_dialer(Arc::new(OldPeer(seen.clone())));
    let links = goat2_host::remote_links::RemoteLinks::with_cache(
        &peer_a._dir.path().join("remote_cards.sqlite"),
    )
    .unwrap();
    let _ = peer_a.host.set_remote_links(links);

    let tokens = peer_a.host.secrets_state().client_tokens();
    let made = tokens
        .create(CreateClientTokenRequest {
            label: "Laptop".into(),
            mode: Some(ClientTokenMode::FullAccess),
            scopes: None,
            ttl_secs: Some(3600),
        })
        .unwrap();
    let grant = tokens.verify(&made.token).unwrap();
    let caller = Caller {
        process_generation: 1,
        thread_id: ThreadId::new(format!("client:{}", grant.token_id)),
        run_id: RunId::new("client"),
        kind: ThreadKind::User,
    };
    let launch = async |args: Value| {
        let args: ThreadLaunchArgs = serde_json::from_value(args).unwrap();
        ACTIVE_OUTSIDE_CLIENT
            .scope(
                Some(grant.clone()),
                peer_a.host.mcp().thread_launch(&caller, args),
            )
            .await
    };

    // A parent is on this machine only: refused before the peer hears of it.
    let refused = launch(
        json!({"title": "T", "host": "peer-old", "scratch": true, "parentThreadId": "thr_any"}),
    )
    .await;
    assert!(
        matches!(&refused, SurfaceResult::Error { error } if error.reason == "invalid_params"),
        "{refused:?}"
    );
    assert!(seen.lock().unwrap().is_empty());

    let args = json!({"title": "Build", "host": "peer-old", "scratch": true, "message": "go",
        "jobKey": "release", "jobTitle": "Release", "agent": "Cursor", "clientRequestId": "r1"});
    let launched = unwrap_ok(launch(args.clone()).await);
    assert_eq!(launched["threadId"], "thr_on_old");
    assert_eq!(launched["job"]["title"], "Release", "{launched}");
    let frame = seen.lock().unwrap()[0].clone();
    for field in frame["body"].as_object().unwrap().keys() {
        assert!(LAUNCH_FIELDS.contains(&field.as_str()), "{field}: {frame}");
    }
    let again = unwrap_ok(launch(args).await);
    assert_eq!(
        again["job"], launched["job"],
        "a repeat answers the same job"
    );
    assert_eq!(seen.lock().unwrap().len(), 1);

    // The peer's card names a job of its own: this host's job takes its place.
    let mut card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.id = ThreadId::new("thr_on_old");
    card.card_seq = 1;
    card.external_job_id = Some(ExternalJobId::new("job_theirs"));
    let mut other = card.clone();
    other.id = ThreadId::new("thr_not_ours");
    other.card_seq = 2;
    let hub = WsHost::remote_cards(&peer_a.host).expect("the hub");
    let machine: MachineRef =
        serde_json::from_value(json!({"nodeId": "peer-old", "name": "Old Mac"})).unwrap();
    let mut feed = hub.attach(machine).unwrap();
    feed.apply(|p| {
        let mut out = p.changed(card);
        out.extend(p.changed(other));
        out.extend(p.caught_up(Epoch::new("e"), 2));
        (out, ())
    });
    let held = hub.card("peer-old", &ThreadId::new("thr_on_old")).unwrap();
    assert_eq!(
        held.external_job_id.as_ref().map(ExternalJobId::as_str),
        launched["job"]["jobId"].as_str()
    );
    assert_eq!(held.origin_client.as_ref().unwrap().label, "Laptop");
    let foreign = hub
        .card("peer-old", &ThreadId::new("thr_not_ours"))
        .unwrap();
    assert_eq!(foreign.external_job_id, None);
}
