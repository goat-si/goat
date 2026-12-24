//! remote_vault through two hosts: the Vault item is on A, the asking run is on B, and each can reach the other.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use goat2_contracts::{RequestId, SecretPlaintext, SecretScope};
use goat2_host::api::SealedSender;
use goat2_host::phones::Phones;
use goat2_host::secrets::{
    CreateManagedSecretInput, FillTarget, LoginDelivery, ManagedSecretsVault, SecretRef,
    system_clock,
};
use goat2_host_mesh::secret_intake::{IntakeKeys, SecretIntake};
use goat2_pen_proto::identity::PenIdentity;

use super::*;

const SITE: &str = "https://deploy.example";
const PHONE: &str = "cccccccccccccccccccccccccc";
const READER: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";

fn identity(seed: u8) -> PenIdentity {
    PenIdentity::from_seeds([seed; 32], [seed + 100; 32]).unwrap()
}

/// Seeds of the Pen identities of A and B.
const A: u8 = 11;
const B: u8 = 12;

struct Keys(u8);

impl IntakeKeys for Keys {
    fn host_identity(&self) -> Option<PenIdentity> {
        Some(identity(self.0))
    }
    fn device_sign_pub(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

/// Reaches one machine by its device id or Pen node id, and proves its Pen node id like the real dialer.
struct Dialer {
    streams: mpsc::Sender<(PeerIo, Peer)>,
    device: &'static str,
    node: String,
    caller: String,
    offline: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl PeerDialer for Dialer {
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        if (host != self.device && host != self.node)
            || self.offline.load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let (client, server) = tokio::io::duplex(1 << 16);
        let peer = Peer {
            node_id: self.caller.clone(),
            name: "caller".into(),
        };
        self.streams
            .send((peer_io(Vec::new(), server), peer))
            .await
            .map_err(|_| RemoteDialError::Unreachable("peer closed".into()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: self.node.clone(),
            peer_name: self.device.into(),
            expect_device: Some(self.device.into()),
        })
    }
}

fn serve(test: &TestHost, me: u8) -> (mpsc::Sender<(PeerIo, Peer)>, tokio::task::JoinHandle<()>) {
    let bound = Arc::new(BoundHost {
        fleet_machines: Arc::default(),
        cards: goat2_mesh::remote::RemoteCards::new(std::num::NonZeroUsize::MIN),
        host: test.host.clone(),
        binding: Mutex::new(None),
        child_machines: Mutex::new(Vec::new()),
        artifact_subscribed: tokio::sync::Notify::new(),
        tamper_artifact: std::sync::atomic::AtomicBool::new(false),
    });
    let access = PeerAccess::new(identity(me).node_id());
    access.set_members([A, B].map(|seed| identity(seed).node_id()).into());
    test.host
        .secrets_state()
        .memory()
        .set_peer_access(Some(access.clone()));
    let (streams, rx) = mpsc::channel(32);
    let server = tokio::spawn(serve_peers(
        rx,
        peer_router(bound, access, WsOptions::default()),
    ));
    (streams, server)
}

struct Two {
    a: TestHost,
    b: TestHost,
    servers: [tokio::task::JoinHandle<()>; 2],
    a_offline: Arc<std::sync::atomic::AtomicBool>,
    thread: ThreadId,
    caller: Caller,
}

impl Two {
    async fn new() -> Self {
        let a = host_full("device-a", None, false).await;
        let b = host_full("device-b", None, false).await;
        let ((to_a, serve_a), (to_b, serve_b)) = (serve(&a, A), serve(&b, B));
        let a_offline = Arc::new(std::sync::atomic::AtomicBool::new(false));
        a.host.set_peer_dialer(Arc::new(Dialer {
            streams: to_b,
            device: "device-b",
            node: identity(B).node_id(),
            caller: identity(A).node_id(),
            offline: Arc::default(),
        }));
        b.host.set_peer_dialer(Arc::new(Dialer {
            streams: to_a,
            device: "device-a",
            node: identity(A).node_id(),
            caller: identity(B).node_id(),
            offline: a_offline.clone(),
        }));
        for (test, me, other) in [(&a, A, B), (&b, B, A)] {
            let intake = Arc::new(SecretIntake::open_in(test._dir.path(), Box::new(Keys(me))));
            let now = test.host.secret_now_ms();
            intake.compare_nodes(&[identity(other).node_id()].into(), now);
            assert!(test.host.set_secret_intake(intake));
        }
        let (thread, caller) = running_thread_with_caller(&b).await;
        Self {
            a,
            b,
            servers: [serve_a, serve_b],
            a_offline,
            thread,
            caller,
        }
    }

    fn vault(test: &TestHost) -> ManagedSecretsVault {
        ManagedSecretsVault::open(test._dir.path().join("secrets"), system_clock()).unwrap()
    }

    /// An item in A's Vault.
    fn save(&self, name: &str, site: &str) -> String {
        let input = CreateManagedSecretInput {
            name: name.into(),
            scope: SecretScope::Global,
            domain: Some(site.into()),
            description: Some(format!("alice {SECRET_CANARY}")),
            value: SecretPlaintext::new(SECRET_CANARY),
        };
        Self::vault(&self.a).create(input).unwrap().id
    }

    fn input(&self, kind: SecretRequestKindKnown, key: &str) -> RequestSecretInput {
        RequestSecretInput {
            kind: Some(kind),
            label: "Deploy key".into(),
            reason: "Required for task.".into(),
            placeholder: None,
            delivery: None,
            origin: Some(SITE.into()),
            timeout_ms: Some(30_000),
            client_request_id: Some(key.into()),
            wait: Some(false),
        }
    }

    async fn collect(&self, input: RequestSecretInput) -> SurfaceResult {
        self.b.host.mcp().handoff_create(&self.caller, input).await
    }

    async fn ask(&self, kind: SecretRequestKindKnown, key: &str) -> RequestId {
        match self.collect(self.input(kind, key)).await {
            SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id.to_string().into(),
            other => panic!("expected needs_human, got {other:?}"),
        }
    }

    /// The command from a window or phone of one host. On A the thread is on another machine.
    async fn command(
        &self,
        on: &TestHost,
        sender: SealedSender,
        request: &RequestId,
        action: Value,
    ) -> CommandReply {
        let mut frame = json!({"type": "remote_vault", "reqId": "r", "clientRequestId": "c",
            "threadId": self.thread, "requestId": request, "action": action});
        if std::ptr::eq(on, &self.a) {
            frame["machine"] = json!({"nodeId": "device-b", "name": "B"});
        }
        let reply = on
            .host
            .sealed_secret_command(sender, serde_json::from_value(frame).unwrap())
            .await;
        assert!(!format!("{reply:?}").contains(SECRET_CANARY));
        reply
    }

    fn is_open(&self, request: &RequestId) -> bool {
        let fold = self.b.host.store().fold(&self.thread).unwrap();
        fold.open_requests.iter().any(|r| r.request_id == *request)
    }

    async fn close(self) {
        self.a.host.shutdown().await;
        self.b.host.shutdown().await;
        self.servers.iter().for_each(|server| server.abort());
        for dir in [&self.a, &self.b].map(|test| test._dir.path().to_path_buf()) {
            for file in files_containing(&dir, SECRET_CANARY) {
                // A's index holds the description. Nothing on B may hold the value.
                assert!(
                    file.ends_with("secrets/managed-secrets.json")
                        && file.starts_with(self.a._dir.path()),
                    "{}",
                    file.display()
                );
            }
        }
    }
}

fn send_once(item: &str, site: &str) -> Value {
    json!({"type": "transfer_once", "vaultHost": {"nodeId": "device-a", "name": "A"}, "itemId": item,
        "canonicalOrigin": site})
}

fn run_there(item: &str) -> Value {
    json!({"type": "run_there", "vaultHost": {"nodeId": "device-a", "name": "A"}, "itemId": item})
}

fn reason(reply: CommandReply) -> String {
    reply.unwrap_err().reason
}

fn none_on_b(two: &Two) {
    assert_eq!(
        files_containing(two.b._dir.path(), SECRET_CANARY),
        Vec::<std::path::PathBuf>::new()
    );
}

#[tokio::test]
async fn a_person_at_the_vault_sends_an_item_once_and_the_asker_keeps_no_copy() {
    let two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    let sent = two
        .command(
            &two.a,
            SealedSender::LocalWindow,
            &request,
            send_once(&item, SITE),
        )
        .await
        .unwrap();
    assert_eq!(sent.secret_receipt.unwrap().request_id, request);
    assert!(!two.is_open(&request));
    none_on_b(&two);

    let secret_ref = match two
        .collect(two.input(SecretRequestKindKnown::Secret, "one"))
        .await
    {
        SurfaceResult::Ok { value, .. } => SecretRef::new(value["secretRef"].as_str().unwrap()),
        other => panic!("expected the saved ref, got {other:?}"),
    };
    let secrets = two.b.host.secret_requests().unwrap().clone();
    let fill = || {
        secrets.use_secret(
            FillTarget {
                secret_ref: &secret_ref,
                thread_id: &two.thread,
                origin: SITE,
            },
            |value| async move {
                assert_eq!(value.expose(), SECRET_CANARY);
                Ok::<_, ()>(LoginDelivery::Complete)
            },
        )
    };
    assert_eq!(fill().await.unwrap(), LoginDelivery::Complete);
    assert!(fill().await.is_err());
    none_on_b(&two);

    // Another tap finds a closed request, and B's own Vault never got an item.
    let again = two
        .command(
            &two.a,
            SealedSender::LocalWindow,
            &request,
            send_once(&item, SITE),
        )
        .await;
    assert_eq!(reason(again), "secret_request_not_open");
    assert!(Two::vault(&two.b).list().unwrap().is_empty());
    let audit =
        std::fs::read_to_string(two.a._dir.path().join("audit/remote-calls.jsonl")).unwrap();
    assert!(audit.contains("vault_transfer:person") && audit.contains(&identity(B).node_id()));
    two.close().await;
}

#[tokio::test]
async fn an_unused_item_is_gone_when_the_run_ends() {
    let two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    two.command(
        &two.a,
        SealedSender::LocalWindow,
        &request,
        send_once(&item, SITE),
    )
    .await
    .unwrap();
    let secrets = two.b.host.secret_requests().unwrap().clone();
    assert!(secrets.saved_ref(&two.thread, &request).is_some());
    assert!(two.b.fake.finish_turn(&two.thread, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while secrets.saved_ref(&two.thread, &request).is_some() {
            // discipline-allow: test-fixed-sleep polls for the wipe, bounded by the timeout around it
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the value is wiped with the run");
    two.close().await;
}

#[tokio::test]
async fn only_a_person_at_the_vault_can_approve() {
    let two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    let phone = |id: &str, seed: u8| SealedSender::Phone {
        id: id.into(),
        noise_pub: URL_SAFE_NO_PAD.encode(identity(seed).noise_pub()),
    };
    // A phone that A lists, and the same one with another key.
    let list = json!({"phones": [{
        "id": PHONE, "noisePub": URL_SAFE_NO_PAD.encode(identity(20).noise_pub()),
        "name": "Phone", "platform": "ios", "pairedAt": "2026-12-01T00:00:00Z",
    }, {
        "id": READER, "noisePub": URL_SAFE_NO_PAD.encode(identity(22).noise_pub()), "scopes": ["orchestration:read"],
        "name": "Reader", "platform": "ios", "pairedAt": "2026-12-01T00:00:00Z",
    }]});
    std::fs::create_dir_all(two.a._dir.path().join("mesh")).unwrap();
    std::fs::write(two.a._dir.path().join("mesh/phones.json"), list.to_string()).unwrap();
    let phones = two
        .a
        .host
        .phones_or_init(|| Arc::new(Phones::load(two.a._dir.path())));
    assert!(
        phones
            .session_grant(PHONE, &URL_SAFE_NO_PAD.encode(identity(20).noise_pub()))
            .is_some()
    );

    for sender in [
        SealedSender::WebSession,
        SealedSender::Browser,
        phone(PHONE, 21),
        phone(READER, 22),
        phone("dddddddddddddddddddddddddd", 20),
    ] {
        let refused = two
            .command(&two.a, sender, &request, send_once(&item, SITE))
            .await;
        assert_eq!(reason(refused), "approve_on_vault_host");
    }
    // The asker's own window cannot vouch for a person at the Vault.
    let forged = two
        .command(
            &two.b,
            SealedSender::LocalWindow,
            &request,
            send_once(&item, SITE),
        )
        .await;
    assert_eq!(reason(forged), "approve_on_vault_host");
    assert!(two.is_open(&request));
    none_on_b(&two);

    two.command(&two.a, phone(PHONE, 20), &request, send_once(&item, SITE))
        .await
        .unwrap();
    assert!(!two.is_open(&request));
    two.close().await;
}

#[tokio::test]
async fn what_does_not_fit_is_refused_before_the_request_is_used() {
    let two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let other = two.save("OTHER", "other.example");
    let secret = two.ask(SecretRequestKindKnown::Secret, "one").await;
    let login = two.ask(SecretRequestKindKnown::Login, "two").await;
    let window = || SealedSender::LocalWindow;
    for (request, action, expected) in [
        (&login, send_once(&item, SITE), "secret_request_changed"),
        (&secret, send_once(&other, SITE), "vault_item_changed"),
        (
            &secret,
            send_once(&item, "https://other.example"),
            "secret_request_changed",
        ),
        (
            &secret,
            send_once("sec_00000000000000000000000000000000", SITE),
            "vault_item_changed",
        ),
        (
            &"sec_none".into(),
            send_once(&item, SITE),
            "secret_request_not_open",
        ),
    ] {
        let refused = two.command(&two.a, window(), request, action).await;
        assert_eq!(reason(refused), expected);
    }
    assert!(two.is_open(&secret) && two.is_open(&login));
    none_on_b(&two);
    // The right one still goes through.
    two.command(&two.a, window(), &secret, send_once(&item, SITE))
        .await
        .unwrap();
    two.close().await;
}

#[tokio::test]
async fn running_there_tells_the_agent_where_and_leaves_no_item_name_in_the_log() {
    let two = Two::new().await;
    let item = two.save("DEPLOY_NAME_7731", "deploy.example");
    for (n, on) in [&two.a, &two.b].into_iter().enumerate() {
        let key = format!("run-{n}");
        let request = two.ask(SecretRequestKindKnown::Login, &key).await;
        two.command(on, SealedSender::LocalWindow, &request, run_there(&item))
            .await
            .unwrap();
        let told = match two
            .collect(two.input(SecretRequestKindKnown::Login, &key))
            .await
        {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("expected the machine, got {other:?}"),
        };
        assert_eq!(told["status"], "run_on_vault_host");
        assert_eq!(told["next"]["args"]["target"]["host"], "device-a");
        let again = two
            .command(on, SealedSender::LocalWindow, &request, run_there(&item))
            .await;
        assert_eq!(reason(again), "secret_request_not_open");
    }
    let gone = two.ask(SecretRequestKindKnown::Login, "gone").await;
    Two::vault(&two.a).revoke(&item).unwrap();
    let refused = two
        .command(&two.b, SealedSender::LocalWindow, &gone, run_there(&item))
        .await;
    assert_eq!(reason(refused), "vault_item_changed");
    two.a_offline
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let refused = two
        .command(&two.b, SealedSender::LocalWindow, &gone, run_there(&item))
        .await;
    assert_eq!(reason(refused), "peer_unreachable");
    assert!(two.is_open(&gone));
    let named = files_containing(&two.b._dir.path().join("threads"), "DEPLOY_NAME_7731");
    assert_eq!(named, Vec::<std::path::PathBuf>::new());
    two.close().await;
}

#[tokio::test]
async fn the_general_command_path_refuses_it() {
    let two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    for action in [json!({"type": "locate"}), send_once(&item, SITE)] {
        for test in [&two.a, &two.b] {
            let frame = json!({"type": "remote_vault", "reqId": "r", "clientRequestId": "c", "threadId": two.thread,
                "requestId": request, "action": action});
            let reply = test
                .host
                .command(serde_json::from_value(frame).unwrap())
                .await;
            assert_eq!(reason(reply), "not_available");
        }
    }
    assert!(two.is_open(&request));
    two.close().await;
}

#[tokio::test]
async fn a_thread_without_personal_vaults_is_offered_nothing_and_gets_nothing() {
    let mut two = Two::new().await;
    let item = two.save("DEPLOY", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    let opened = two.b.host.store().fold(&two.thread).unwrap().open_requests[0].clone();
    let bot = goat2_host::bot::registry::create_bot(
        &two.b.host,
        "Guest".into(),
        "test".into(),
        serde_json::from_value(json!({"shape": "circle", "color": "blue", "goat": false})).unwrap(),
        serde_json::from_value(json!({"instanceId": "codex", "model": "gpt-5"})).unwrap(),
        goat2_contracts::BotRole::Member,
    )
    .unwrap();
    let mut caps = goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES;
    caps.personal_vaults = false;
    let frame = json!({"type": "update_bot", "reqId": "u", "clientRequestId": "u", "botId": bot.bot_id, "capabilities": caps});
    let updated = two
        .b
        .host
        .command(serde_json::from_value(frame).unwrap())
        .await;
    updated.unwrap();
    // The same request in the bot's thread, as an outside program could have left it there.
    let events = vec![goat2_contracts::LogEvent::RequestOpened(opened)];
    two.b
        .host
        .store()
        .append(&bot.session_thread_id, events)
        .unwrap();
    two.thread = bot.session_thread_id;

    for (on, action) in [
        (&two.b, json!({"type": "locate"})),
        (&two.b, run_there(&item)),
        (&two.a, json!({"type": "locate"})),
        (&two.a, send_once(&item, SITE)),
    ] {
        let refused = two
            .command(on, SealedSender::LocalWindow, &request, action.clone())
            .await;
        assert_eq!(reason(refused), "not_allowed", "{action}");
    }
    assert!(two.is_open(&request));
    none_on_b(&two);
    two.close().await;
}

/// Behind a proxy or in a temporary web session the host cannot tell who looks.
#[tokio::test]
async fn only_the_persons_own_devices_see_items_of_other_machines() {
    let two = Two::new().await;
    let item = two.save("DEPLOY_NAME_5520", "deploy.example");
    let request = two.ask(SecretRequestKindKnown::Secret, "one").await;
    for on in [&two.a, &two.b] {
        for sender in [SealedSender::WebSession, SealedSender::Browser] {
            for action in [json!({"type": "locate"}), run_there(&item)] {
                let refused = two.command(on, sender.clone(), &request, action).await;
                assert_eq!(reason(refused), "not_allowed", "{sender:?}");
            }
        }
        let locate = json!({"type": "locate"});
        let shown = two
            .command(on, SealedSender::LocalWindow, &request, locate)
            .await;
        let items = shown.unwrap().remote_vault.unwrap().items;
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "DEPLOY_NAME_5520");
    }
    assert!(two.is_open(&request));
    two.close().await;
}
