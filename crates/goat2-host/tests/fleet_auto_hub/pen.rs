//! Two isolated Pen control sockets. Only the daemon is simulated. The real
//! service dialers, local delivery proofs, listeners and peer gates run on both hosts.
use super::*;
use goat2_host::control_plane::PenRaftDialer;
use goat2_host::pen_links::{Bindings, PenLinks};
use goat2_host::pen_service::{RAFT_SERVICE, SERVICE, dispatch_raft_delivery, pen_node};
use goat2_host::remote_links::RemoteLinks;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{PeerAccess, accept_delivery, peer_router, serve_peers};
use goat2_mesh::pen::{
    DeliveryPin, PenChannel, ServiceKey, SnapshotMember, decode_key32, encode_key32,
    listen_deliveries, service_answer,
};
use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, copy};
use tokio::net::{TcpStream, UnixListener, UnixStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

#[derive(Clone)]
struct Endpoint {
    port: u16,
    key: ServiceKey,
}

impl Endpoint {
    async fn deliver(&self, service: &str, identity: &str) -> io::Result<TcpStream> {
        let stream = TcpStream::connect(("127.0.0.1", self.port)).await?;
        stream.set_nodelay(true)?;
        let mut stream = BufReader::new(stream);
        let nd = rand::random();
        let hello = format!("PENSVC/1 {}\n", encode_key32(&nd));
        stream.write_all(hello.as_bytes()).await?;
        let mut answer = String::new();
        stream.read_line(&mut answer).await?;
        let ng = answer
            .split_once(' ')
            .and_then(|(s, _)| decode_key32(s))
            .ok_or_else(|| io::Error::other("missing delivery challenge"))?;
        let channel = PenChannel::Release;
        if service_answer(channel, &self.key, service, &nd, &ng) != answer.as_bytes() {
            return Err(io::Error::other("wrong service proof"));
        }
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.bytes()).unwrap();
        mac.update(format!("{}-svc/1 pen", channel.proto()).as_bytes());
        mac.update(&nd);
        mac.update(&ng);
        mac.update(identity.as_bytes());
        let proof = encode_key32(&mac.finalize().into_bytes().into());
        stream
            .write_all(format!("{identity} {proof}\n").as_bytes())
            .await?;
        Ok(stream.into_inner())
    }
}

pub struct Pen {
    pub access: Arc<PeerAccess>,
    links: Arc<PenLinks>,
    bindings: Arc<Bindings>,
    pub mesh: String,
    pub wrong_noise: Arc<AtomicBool>,
    peer: Endpoint,
    raft: Endpoint,
    /// Whether this computer's own dials get through.
    network: watch::Sender<bool>,
    tasks: JoinSet<()>,
}

impl Pen {
    pub fn assert_running(&mut self) {
        if let Some(task) = self.tasks.try_join_next() {
            panic!("Pen fixture stopped: {task:?}");
        }
    }

    /// Cut or restore every stream this computer opened. Cut both ends to take one off the network.
    #[allow(dead_code)] // Shared fixture: used by fleet_auto_hub, unused by board_* test targets.
    pub fn online(&self, up: bool) {
        self.network.send_replace(up);
    }

    async fn listen(desktop: &Desktop, mesh: &str, member: &Value) -> Self {
        let id = member["nodeId"].as_str().unwrap();
        let access = PeerAccess::new(id);
        let mut tasks = JoinSet::new();
        let (send, receive) = mpsc::channel(32);
        let app = peer_router(
            Arc::new(desktop.host.clone()),
            access.clone(),
            WsOptions::default(),
        );
        tasks.spawn(serve_peers(receive, app));

        let mut bind = async |name: &'static str| {
            let key = ServiceKey::random();
            let (pin, rx) = watch::channel(DeliveryPin {
                channel: PenChannel::Release,
                key: key.clone(),
                name: name.into(),
                mesh: mesh.into(),
                self_id: id.into(),
            });
            let mut listener = listen_deliveries(rx).await.unwrap();
            let port = listener.port;
            let gate = access.clone();
            let cp = desktop.cp.clone();
            let tx = send.clone();
            tasks.spawn(async move {
                let _pin = pin;
                while let Some(delivery) = listener.deliveries.recv().await {
                    if name == RAFT_SERVICE {
                        dispatch_raft_delivery(delivery, &gate, &cp);
                    } else if let Some(peer) = accept_delivery(&gate, delivery) {
                        tx.send(peer).await.unwrap();
                    }
                }
            });
            Endpoint { port, key }
        };
        let peer = bind(SERVICE).await;
        let raft = bind(RAFT_SERVICE).await;
        let host = &desktop.host;
        let node = pen_node(desktop.dir.path());
        std::fs::create_dir_all(&node.dir).unwrap();
        std::fs::write(node.dir.join("channel"), "release\n").unwrap();
        let bindings = Arc::new(Bindings::load(desktop.dir.path()));
        let remote = RemoteLinks::new();
        assert!(host.set_remote_links(remote.clone()).is_ok());
        // No installed Pen binary or pipe fallback may participate.
        let binary = node.dir.join("no-pipe");
        let links = PenLinks::new(
            node.clone(),
            binary.clone(),
            id.into(),
            remote,
            bindings.clone(),
            host.identity_alerts().clone(),
        );
        links.set_peer_access(access.clone());
        host.memory().set_peer_access(Some(access.clone()));
        *host.pen_links_slot().lock().unwrap() = Some(links.clone());
        desktop.cp.attach_transport(
            Arc::new(PenRaftDialer::new(
                node,
                binary,
                desktop.cp.peers(),
                bindings.clone(),
            )),
            Some(bindings.clone()),
        );
        Self {
            access,
            links,
            bindings,
            mesh: mesh.into(),
            wrong_noise: Arc::default(),
            peer,
            raft,
            network: watch::Sender::new(true),
            tasks,
        }
    }

    fn attach(&mut self, desktop: &Desktop, other: &Pen, vector: &Value) {
        let node = pen_node(desktop.dir.path());
        let records = &vector["view"]["arrival"];
        std::fs::write(
            node.dir.join("mesh.json"),
            json!({"records": records}).to_string(),
        )
        .unwrap();
        let founder = node
            .founder_node_id(&self.mesh)
            .expect("verified founding record");
        self.links.set_founder_node_id(Some(founder));
        let members = vector["view"]["members"].as_array().unwrap();
        let snapshot: Vec<_> = members
            .iter()
            .map(|m| SnapshotMember {
                node_id: m["nodeId"].as_str().unwrap().into(),
                noise_pub: m["noisePub"].as_str().unwrap().into(),
                name: m["name"].as_str().unwrap().into(),
                online: true,
            })
            .collect();
        let local = members
            .iter()
            .find(|m| m["nodeId"] == self.access.self_id())
            .unwrap();
        let remote = members
            .iter()
            .find(|m| m["nodeId"] == other.access.self_id())
            .unwrap();
        let daemon = Arc::new(Daemon {
            ls: json!({"self":self.access.self_id(), "meshId":self.mesh, "members":members,
                "revoked":[]}),
            caller: local.clone(),
            target: remote.clone(),
            peer: other.peer.clone(),
            raft: other.raft.clone(),
            wrong_noise: self.wrong_noise.clone(),
            network: self.network.subscribe(),
        });
        let socket = UnixListener::bind(node.socket_path()).unwrap();
        self.tasks.spawn(async move {
            let mut calls = JoinSet::new();
            loop {
                tokio::select! {
                    next = socket.accept() => {
                        let (stream, _) = next.unwrap();
                        calls.spawn(daemon.clone().handle(stream));
                    }
                    Some(result) = calls.join_next() => {
                        if let Err(e) = result.unwrap() {
                            assert!(matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset | io::ErrorKind::UnexpectedEof), "{e}");
                        }
                    }
                }
            }
        });
        self.access
            .set_members(snapshot.iter().map(|m| m.node_id.clone()).collect());
        self.access.set_fleet_hub_mesh(Some(&self.mesh));
        desktop.cp.sync_pen_snapshot(&snapshot, &self.bindings);
        self.links.sync(&snapshot);
    }
}

impl Drop for Pen {
    fn drop(&mut self) {
        self.access.close_all();
        self.links.stop();
    }
}

pub async fn pair(a: &Desktop, b: &Desktop) -> (Pen, Pen) {
    let vector: Value =
        serde_json::from_str(include_str!("../../../../pen/protocol/vectors/mesh.json")).unwrap();
    let mesh = vector["meshId"].as_str().unwrap();
    let members = vector["view"]["members"].as_array().unwrap();
    let mut first = Pen::listen(
        a,
        mesh,
        members.iter().find(|m| m["name"] == "founder").unwrap(),
    )
    .await;
    let mut second = Pen::listen(
        b,
        mesh,
        members.iter().find(|m| m["name"] == "dave").unwrap(),
    )
    .await;
    first.attach(a, &second, &vector);
    second.attach(b, &first, &vector);
    wait("two-way TOFU over the peer routers", || {
        assert!(
            first.links.alerts().is_empty() && second.links.alerts().is_empty(),
            "identity alert"
        );
        first.assert_running();
        second.assert_running();
        first.links.resolve_bound_device(B).as_deref() == Some(second.access.self_id())
            && second.links.resolve_bound_device(A).as_deref() == Some(first.access.self_id())
    })
    .await;
    (first, second)
}

struct Daemon {
    ls: Value,
    caller: Value,
    target: Value,
    peer: Endpoint,
    raft: Endpoint,
    wrong_noise: Arc<AtomicBool>,
    network: watch::Receiver<bool>,
}

impl Daemon {
    async fn handle(self: Arc<Self>, stream: UnixStream) -> io::Result<()> {
        let mut stream = BufReader::new(stream);
        let mut line = String::new();
        stream.read_line(&mut line).await?;
        let req: Value = serde_json::from_str(&line)?;
        let mesh = &self.ls["meshId"];
        let mut network = self.network.clone();
        let mut delivery = None;
        let response = match req["op"].as_str() {
            Some("ls") => self.ls.clone(),
            Some("account.status") => json!({"meshId":mesh, "bound":false,
                "signedIn":false, "acctGen":0, "deleting":false}),
            Some("service.dial") if !*network.borrow() => json!({"error":"peer offline"}),
            Some("service.dial") => {
                assert_eq!(req["nodeId"], self.target["nodeId"]);
                assert_eq!(req["noisePub"], self.target["noisePub"]);
                let service = req["name"].as_str().unwrap();
                let endpoint = match service {
                    SERVICE => &self.peer,
                    RAFT_SERVICE => &self.raft,
                    _ => panic!("unexpected service"),
                };
                // A signed delivery from the expected node but the wrong Noise key
                // must fail on the receiver, independently of the caller's own checks.
                let caller = &self.caller;
                let noise = if service == SERVICE && self.wrong_noise.load(Ordering::SeqCst) {
                    &self.target["noisePub"]
                } else {
                    &caller["noisePub"]
                };
                let identity = format!(
                    r#"{{"v":1,"mesh":{mesh},"self":{},"caller":{{"nodeId":{},"signPub":{},"noisePub":{noise},"name":{}}},"stream":"{service}"}}"#,
                    self.target["nodeId"], caller["nodeId"], caller["signPub"], caller["name"]
                );
                delivery = Some(endpoint.deliver(service, &identity).await?);
                json!({"t":"ready","nodeId":req["nodeId"],"noisePub":req["noisePub"],"path":"pen-path v1 direct lan"})
            }
            _ => json!({"error":"unsupported test daemon operation"}),
        };
        stream.write_all(format!("{response}\n").as_bytes()).await?;
        if let Some(mut tcp) = delivery {
            // Pen CONTRACT "Service dial": the client writes length-prefixed
            // frames and reads raw bytes. A zero length half-closes the stream.
            let (mut client, mut reply) = tokio::io::split(stream);
            let (mut remote, mut send) = tcp.split();
            let forward = async {
                loop {
                    let len = client.read_u32().await? as usize;
                    if len == 0 {
                        return send.shutdown().await;
                    }
                    assert!(len <= 1 << 20);
                    let mut body = vec![0; len];
                    client.read_exact(&mut body).await?;
                    send.write_all(&body).await?;
                }
            };
            let exchange = async {
                tokio::try_join!(forward, async {
                    copy(&mut remote, &mut reply).await?;
                    reply.shutdown().await
                })
            };
            tokio::select! {
                done = exchange => { done?; }
                _ = network.wait_for(|up| !up) => {}
            }
        }
        Ok(())
    }
}
