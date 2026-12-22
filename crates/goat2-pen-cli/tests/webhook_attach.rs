//! Op webhook.attach on a real daemon, its uplink on a served relay with a webhook listener.
#![cfg(unix)]

#[path = "../../goat2-pen-node/tests/p2c_support.rs"]
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use goat2_pen_proto::webhook::{
    Answer, EdgeAck, HostCommand, HostEvent, Registration, Request, ToNode, ToRelay, attach_len,
    encode_attach,
};
use goat2_pen_relay::serve::server::{EntitlementOptions, ServeOptions, TlsMode, listen, serve_on};
use goat2_pen_relay::webhook_ingress::WebhookListenerConfig;
use goat2_pen_relay::{CoreRelayFactory, NoHooks};
use support::*;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;

const HOST: &str = "hooks.example.com";

async fn relay(state: &Path, signer: &Signer) -> (String, SocketAddr) {
    let ln = listen("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", ln.local_addr().unwrap());
    let mut opts = ServeOptions::new("", TlsMode::Plain);
    opts.config.webhook_ingress = Some(WebhookListenerConfig::new(
        "127.0.0.1:0".into(),
        HOST.into(),
        state.join("routes.json"),
    ));
    let (keys, _) =
        goat2_pen_relay::serve::keys::read_entitlement_keys(&[signer.key_flag()], None).unwrap();
    opts.entitlement = Some(EntitlementOptions {
        keys,
        ..EntitlementOptions::default()
    });
    opts.getenv = Some(Arc::new(|_: &str| String::new()));
    let (tx, hooks) = tokio::sync::oneshot::channel();
    opts.webhook_ready = Some(Box::new(move |addr| tx.send(addr).unwrap()));
    tokio::spawn(async move {
        let forever = std::future::pending::<()>();
        serve_on(
            opts,
            ln,
            forever,
            |_| {},
            Arc::new(NoHooks),
            &CoreRelayFactory,
        )
        .await
    });
    (url, hooks.await.unwrap())
}

struct Host(BufReader<UnixStream>);

impl Host {
    async fn attach(sock: &Path) -> Host {
        let mut c = BufReader::new(UnixStream::connect(sock).await.unwrap());
        c.write_all(b"{\"op\":\"status\",\"continue\":true}\n{\"op\":\"webhook.attach\"}\n")
            .await
            .unwrap();
        let mut line = String::new();
        c.read_line(&mut line).await.unwrap();
        line.clear();
        c.read_line(&mut line).await.unwrap();
        assert_eq!(line, "{\"t\":\"webhook.attached\"}\n");
        Host(c)
    }

    async fn next(&mut self) -> HostEvent {
        let read = async {
            let mut header = [0; 4];
            self.0.read_exact(&mut header).await.unwrap();
            let mut body = vec![0; attach_len(header).unwrap()];
            self.0.read_exact(&mut body).await.unwrap();
            serde_json::from_slice(&body).unwrap()
        };
        tokio::time::timeout(WAIT, read).await.expect("an event")
    }

    async fn message(&mut self) -> (u64, u32, ToNode) {
        loop {
            if let HostEvent::Message { link, id, message } = self.next().await {
                return (link, id, message);
            }
        }
    }

    async fn say(&mut self, link: u64, id: u32, message: ToRelay) {
        let bytes = encode_attach(&HostCommand { link, id, message }).unwrap();
        self.0.write_all(&bytes).await.unwrap();
    }
}

async fn http(addr: SocketAddr, method: &str, path: &str) -> u16 {
    let mut c = tokio::net::TcpStream::connect(addr).await.unwrap();
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {HOST}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    c.write_all(head.as_bytes()).await.unwrap();
    let mut text = String::new();
    c.read_to_string(&mut text).await.unwrap();
    text.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_host_attaches_and_answers_deliveries_until_it_leaves() {
    let state = tempfile::tempdir().unwrap();
    let signer = Signer::new();
    let (url, hooks) = relay(state.path(), &signer).await;
    let s = scratch(std::slice::from_ref(&url));
    let node_id = s.identity().node_id();
    let mut opts = link_options(None);
    let token = TestToken::default();
    *token.0.lock().unwrap() = signer.token(&node_id, 3600);
    opts.entitlement = Some(Arc::new(token));
    let d = start(options(&s, false, &Logs::default()), &[&lane(opts)]).await;
    until("uplink up", || d.core.relays().uplink_state() == "up").await;

    let mut host = Host::attach(&s.sock()).await;
    let second = call(&s.sock(), "{\"op\":\"webhook.attach\"}").await;
    assert!(second["error"].as_str().unwrap().contains("another host"));

    let (link, _, welcome) = host.message().await;
    assert!(matches!(welcome, ToNode::Welcome { .. }), "{welcome:?}");
    let path = format!("/v1/hooks/whpub_{}", "A".repeat(43));
    let registration = Registration {
        account_id: "acct-p2c".into(),
        verified_custom_domain_host: None,
        normalized_host: HOST.into(),
        opaque_token: path.rsplit('/').next().unwrap().into(),
        webhook_id: "hook".into(),
        hub_node_id: node_id,
        hub_epoch: 1,
        max_body_bytes: 1000,
        portable: false,
        hosted_relay_bearer_opt_in: false,
    };
    let request = Request::Register { registration };
    host.say(link, 7, ToRelay::Request { request }).await;
    let answer = Answer::Done;
    assert_eq!(host.message().await, (link, 7, ToNode::Answer { answer }));

    // Small deliveries one after the other: the daemon acknowledges each one's bytes at once.
    for _ in 0..3 {
        let (to, path) = (hooks, path.clone());
        let sent = tokio::spawn(async move { http(to, "POST", &path).await });
        let (link, id, message) = host.message().await;
        assert!(matches!(message, ToNode::Deliver { .. }), "{message:?}");
        let ack = EdgeAck::Stored;
        host.say(link, id, ToRelay::Ack { ack, reason: None }).await;
        assert_eq!(sent.await.unwrap(), 200);
    }

    // The two listeners share no route.
    let relay_addr = url.trim_start_matches("http://").parse().unwrap();
    assert_eq!(http(relay_addr, "POST", &path).await, 404);
    for other in [
        "/v1/node/x",
        "/v1/client/x",
        "/v2/tunnel/x",
        "/v1/push/x",
        "/revocations/push",
    ] {
        assert_eq!(http(hooks, "POST", other).await, 404, "{other}");
    }

    drop(host);
    let mut status = 0;
    for _ in 0..100 {
        status = http(hooks, "POST", &path).await;
        if status == 503 {
            break;
        }
    }
    assert_eq!(status, 503);
    // The place is free again.
    let mut host = Host::attach(&s.sock()).await;
    assert!(matches!(host.message().await.2, ToNode::Welcome { .. }));
    d.stop().await;
}
