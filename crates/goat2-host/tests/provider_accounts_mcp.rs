//! The account tools of agents (docs/design/devlog/2026-12-23-multi-account-mcp-cli-remote.md): provider.use, the
//! account fields of provider.update, provider.list with allHosts, and a sign-in that ends on an account another
//! entry uses. Every call goes through the MCP router of host A.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, HostSettings, MachineRef, MeshHello, ThreadId};
use goat2_host::api::{McpHost as _, WsHost as _};
use goat2_host::core::Host;
use goat2_host::engine::fake::{FakeCall, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{
    MESH_CAP_REMOTE_DISPATCH, Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

mod remote_settings_support;
use remote_settings_support::{BoundHost, TestHost, open_test_host};

const CAPABILITY: &[u8] = b"multi_account_settings/1";

#[derive(Clone)]
enum Link {
    /// A machine that runs this build.
    Live(mpsc::Sender<(PeerIo, Peer)>),
    /// The same, but its hello does not say that it takes account edits.
    NoAccountEdits(mpsc::Sender<(PeerIo, Peer)>),
    /// A machine that knows no remote settings at all.
    Old,
    Dead,
    Hanging,
}

/// The machines host A is bound to, by device id. The Pen node of device-x is node-x.
#[derive(Default)]
struct Fleet {
    links: Mutex<BTreeMap<String, Link>>,
    dials: AtomicUsize,
    /// When not 0, this dial and all later ones fail.
    fail_from: AtomicUsize,
    dialing: AtomicUsize,
    most_dialing: AtomicUsize,
}

impl Fleet {
    fn fail_from_next(&self, nth: usize) {
        self.dials.store(0, Ordering::SeqCst);
        self.fail_from.store(nth, Ordering::SeqCst);
    }
}

fn node_of(device: &str) -> String {
    device.replacen("device-", "node-", 1)
}

fn device_of(id: &str) -> String {
    id.replacen("node-", "device-", 1)
}

fn name_of(device: &str) -> String {
    format!(
        "Mac {}",
        device.trim_start_matches("device-").to_uppercase()
    )
}

#[async_trait]
impl PeerDialer for Fleet {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        let known = self.links.lock().unwrap().contains_key(device_id);
        known.then(|| node_of(device_id))
    }

    fn bound_peers(&self) -> Vec<String> {
        self.links
            .lock()
            .unwrap()
            .keys()
            .map(|d| node_of(d))
            .collect()
    }

    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        let device = device_of(node_id);
        let known = self.links.lock().unwrap().contains_key(&device);
        known.then(|| (device.clone(), name_of(&device)))
    }

    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let nth = self.dials.fetch_add(1, Ordering::SeqCst) + 1;
        let fail_from = self.fail_from.load(Ordering::SeqCst);
        if fail_from != 0 && nth >= fail_from {
            return Err(RemoteDialError::Unreachable("the link broke".into()));
        }
        let device = device_of(host);
        let link = self.links.lock().unwrap().get(&device).cloned();
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let as_peer = |io| {
            let peer = Peer {
                node_id: "node-a".into(),
                name: "Mac A".into(),
            };
            (peer_io(Vec::new(), io), peer)
        };
        match link {
            None => return Err(RemoteDialError::UnknownPeer(host.to_owned())),
            Some(Link::Dead) => {
                let now = self.dialing.fetch_add(1, Ordering::SeqCst) + 1;
                self.most_dialing.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(100)).await; // discipline-allow: test-fixed-sleep the time a dead link takes to fail, so dials overlap
                self.dialing.fetch_sub(1, Ordering::SeqCst);
                return Err(RemoteDialError::Unreachable("no route".into()));
            }
            Some(Link::Hanging) => {
                std::future::pending::<()>().await;
            }
            Some(Link::Live(streams)) => {
                let _ = streams.send(as_peer(server)).await;
            }
            Some(Link::NoAccountEdits(streams)) => {
                let (mut near, far) = tokio::io::duplex(1 << 16);
                let _ = streams.send(as_peer(far)).await;
                // Text from the machine is not masked, so the hello can be changed on its way.
                tokio::spawn(async move {
                    let (mut up, mut down) = ([0u8; 4096], vec![0u8; 1 << 16]);
                    loop {
                        tokio::select! {
                            read = server.read(&mut up) => match read {
                                Ok(n) if n > 0 => if near.write_all(&up[..n]).await.is_err() { return },
                                _ => return,
                            },
                            read = near.read(&mut down) => match read {
                                Ok(n) if n > 0 => {
                                    let bytes = &mut down[..n];
                                    let at = bytes.windows(CAPABILITY.len()).position(|w| w == CAPABILITY);
                                    if let Some(at) = at {
                                        bytes[at + CAPABILITY.len() - 1] = b'0';
                                    }
                                    if server.write_all(bytes).await.is_err() { return }
                                }
                                _ => return,
                            },
                        }
                    }
                });
            }
            Some(Link::Old) => {
                let machine = MachineRef {
                    node_id: device.clone(),
                    name: name_of(&device),
                };
                tokio::spawn(async move {
                    let Ok(mut ws) = tokio_tungstenite::accept_async(server).await else {
                        return;
                    };
                    let hello = HostFrame::MeshHello {
                        hello: MeshHello {
                            protocol_version: 1,
                            min_protocol_version: 1,
                            capabilities: vec![MESH_CAP_REMOTE_DISPATCH.into()],
                            host_version: "0.1.0".into(),
                        },
                        machine,
                    };
                    let hello = serde_json::to_string(&hello).unwrap();
                    let _ = ws.send(Message::Text(hello.into())).await;
                    let _ = ws.next().await;
                });
            }
        }
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: node_of(&device),
            peer_name: name_of(&device),
            expect_device: Some(device),
        })
    }
}

struct Agent {
    url: String,
    token: String,
    thread: ThreadId,
}

impl Agent {
    async fn call(&self, path: &str, args: Value) -> Value {
        let body: Value = reqwest::Client::new()
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": "goat_call", "arguments": {"path": path, "args": args}}
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let text = body["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("unexpected MCP response: {body}"));
        serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
            .unwrap_or_else(|e| panic!("bad JSON ({e}): {text}"))
    }

    /// The value of a call that has to succeed.
    async fn ok(&self, path: &str, args: Value) -> Value {
        let answer = self.call(path, args).await;
        assert_eq!(answer["status"], "ok", "{path}: {answer}");
        answer["value"].clone()
    }

    /// The error of a call that has to fail with reason.
    async fn refused(&self, path: &str, args: Value, reason: &str) -> Value {
        let answer = self.call(path, args).await;
        assert_eq!(answer["error"]["reason"], reason, "{path}: {answer}");
        answer["error"].clone()
    }
}

/// Host A with its MCP router, and the machines it is bound to.
struct World {
    a: TestHost,
    owners: Vec<TestHost>,
    fleet: Arc<Fleet>,
    url: String,
    servers: Vec<tokio::task::JoinHandle<()>>,
}

impl World {
    async fn new() -> Self {
        let a = open_test_host("device-a", "Mac A").await;
        a.fake.set_script(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        let fleet = Arc::new(Fleet::default());
        a.host.set_peer_dialer(fleet.clone());
        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(a.host.clone())),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        a.host.set_mcp_url(url.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Self {
            a,
            owners: Vec::new(),
            fleet,
            url,
            servers: vec![server],
        }
    }

    fn link(&self, device: &str, link: Link) {
        let mut links = self.fleet.links.lock().unwrap();
        links.insert(device.to_owned(), link);
    }

    /// Binds a real second host. Returns its position in owners.
    async fn add_owner(&mut self, device: &str, takes_account_edits: bool) -> usize {
        let owner = open_test_host(device, &name_of(device)).await;
        let bound = Arc::new(BoundHost {
            host: owner.host.clone(),
            binding: Mutex::new(Some("device-a".into())),
        });
        let access = PeerAccess::new(node_of(device).as_str());
        access.set_members(BTreeSet::from(["node-a".to_owned(), node_of(device)]));
        let (streams, rx) = mpsc::channel(64);
        self.servers.push(tokio::spawn(serve_peers(
            rx,
            peer_router(bound, access, WsOptions::default()),
        )));
        let link = if takes_account_edits {
            Link::Live(streams)
        } else {
            Link::NoAccountEdits(streams)
        };
        self.link(device, link);
        self.owners.push(owner);
        self.owners.len() - 1
    }

    async fn agent(&self, title: &str, mode: &str) -> Agent {
        let frame = json!({
            "type": "start_thread", "reqId": title, "clientRequestId": title, "kind": "user",
            "title": title, "runtimeMode": mode, "cwd": "/tmp", "text": "go",
            "modelSelection": {"instanceId": "codex", "model": "gpt-a"},
        });
        let reply = self
            .a
            .host
            .command(serde_json::from_value(frame).unwrap())
            .await
            .unwrap();
        let thread = reply.thread_id.unwrap();
        let started = Instant::now();
        let token = loop {
            let token = self.a.fake.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == thread => Some(mcp_token),
                _ => None,
            });
            if let Some(token) = token
                && let Some(grant) = self.a.host.mcp().grant(&token)
                && self.a.host.mcp().caller(&grant).await.is_ok()
            {
                break token;
            }
            assert!(started.elapsed() < Duration::from_secs(15), "no MCP token");
            tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep polling step of a bounded wait
        };
        Agent {
            url: self.url.clone(),
            token,
            thread,
        }
    }

    async fn approve(&self, agent: &Agent, needs: &Value) {
        assert_eq!(needs["status"], "needs_human", "{needs}");
        let id = needs["handoff"]["handoffId"].as_str().unwrap();
        let frame = json!({
            "type": "resolve_request", "reqId": id, "clientRequestId": format!("yes-{id}"),
            "threadId": agent.thread, "requestId": id, "outcome": "accept",
        });
        let frame = serde_json::from_value(frame).unwrap();
        self.a.host.command(frame).await.unwrap();
    }

    async fn close(self) {
        for server in &self.servers {
            server.abort();
        }
        self.a.host.shutdown().await;
        for owner in &self.owners {
            owner.host.shutdown().await;
        }
    }
}

fn probe(auth: Value) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready", "auth": auth,
        "models": [{"slug": "gpt-a", "name": "GPT A", "isCustom": false, "isDefault": true, "capabilities": null}],
        "checkedAt": "2026-12-04T00:00:00Z"
    }))
    .unwrap()
}

/// Adds an account of codex whose checks answer auth, and waits until the list shows that check.
async fn add(t: &TestHost, id: &str, name: Option<&str>, enabled: bool, auth: Value) {
    let status = auth["status"].clone();
    t.fake.set_probe_for(id, Ok(probe(auth)));
    let mut frame = json!({
        "type": "set_provider_instance", "reqId": id, "clientRequestId": format!("add-{id}"),
        "instanceId": id, "driver": "codex", "enabled": enabled,
    });
    if let Some(name) = name {
        frame["displayName"] = json!(name);
    }
    let frame: ClientFrame = serde_json::from_value(frame).unwrap();
    t.host.command(frame).await.unwrap();
    let shown = |list: &goat2_host::providers::ProviderList| {
        list.as_ref().is_some_and(|rows| {
            rows.iter().any(|row| {
                row.instance_id.as_str() == id
                    && (!enabled || json!(row.probe.auth.status) == status)
            })
        })
    };
    let mut list = goat2_host::api::WsHost::watch_providers(&t.host);
    tokio::time::timeout(Duration::from_secs(10), list.wait_for(shown))
        .await
        .expect("the account was checked")
        .unwrap();
}

fn signed_in() -> Value {
    json!({"status": "authenticated", "type": "chatgpt"})
}

fn settings(host: &Host) -> HostSettings {
    host.settings_store().get()
}

fn default_of(host: &Host) -> Option<String> {
    settings(host).driver_default_accounts.get("codex").cloned()
}

fn use_args(id: &str, key: &str) -> Value {
    json!({"driver": "codex", "instanceId": id, "clientRequestId": key})
}

fn on(device: &str, mut args: Value) -> Value {
    args["host"] = json!(device);
    args
}

#[tokio::test]
async fn choosing_an_account_needs_the_settings_approval_of_its_machine() {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    for t in [&world.a, &world.owners[b]] {
        add(t, "codex_work", None, true, signed_in()).await;
    }
    let agent = world.agent("asks", "approval-required").await;

    let asked = agent
        .call("provider.use", use_args("codex_work", "k"))
        .await;
    assert_eq!(default_of(&world.a.host), None, "ran without the approval");
    world.approve(&agent, &asked).await;
    // The approval did not use the key up.
    let used = agent.ok("provider.use", use_args("codex_work", "k")).await;
    assert_eq!(used["defaultInstanceId"], "codex_work", "{used}");
    assert_eq!(default_of(&world.a.host).as_deref(), Some("codex_work"));
    // It is the approval provider.set_default asks for: that tool runs now.
    let same = json!({"instanceId": "codex_work", "model": "gpt-a", "clientRequestId": "d"});
    agent.ok("provider.set_default", same).await;

    // The approval for this machine does not count for another one.
    let far = on("device-b", use_args("codex_work", "k-b"));
    let asked = agent.call("provider.use", far.clone()).await;
    assert_eq!(default_of(&world.owners[b].host), None, "{asked}");
    world.approve(&agent, &asked).await;
    let used = agent.ok("provider.use", far).await;
    assert_eq!(used["machine"]["nodeId"], "device-b", "{used}");
    let there = default_of(&world.owners[b].host);
    assert_eq!(there.as_deref(), Some("codex_work"));
    world.close().await;
}

#[tokio::test]
async fn provider_use_changes_one_default_on_the_named_machine_and_refuses_accounts_that_cannot_be_it()
 {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    for t in [&world.a, &world.owners[b]] {
        add(t, "codex_work", None, true, signed_in()).await;
        add(t, "codex_off", None, false, signed_in()).await;
        add(
            t,
            "codex_out",
            None,
            true,
            json!({"status": "unauthenticated"}),
        )
        .await;
        add(t, "codex_rest", None, true, signed_in()).await;
        t.host
            .settings_store()
            .update(|s| {
                s.paused_accounts
                    .insert("codex".into(), vec!["codex_rest".into()]);
            })
            .unwrap();
    }
    let agent = world.agent("full", "full-access").await;
    let (home, owner) = (&world.a.host, &world.owners[b].host);

    for (target, other, host) in [(home, owner, "local"), (owner, home, "device-b")] {
        let before = settings(target);
        let untouched = settings(other);
        for (id, reason) in [
            ("codex_gone", "provider_not_found"),
            ("codex_off", "account_disabled"),
            ("codex_rest", "account_paused"),
        ] {
            let args = on(host, use_args(id, &format!("{host}-{id}")));
            agent.refused("provider.use", args, reason).await;
        }
        let mut args = on(host, use_args("codex_work", &format!("{host}-driver")));
        args["driver"] = json!("claudeAgent");
        agent.refused("provider.use", args, "invalid_request").await;
        assert_eq!(settings(target), before, "a refused call changed {host}");

        let args = on(host, use_args("codex_work", &format!("{host}-ok")));
        let used = agent.ok("provider.use", args.clone()).await;
        assert_eq!(used["driver"], "codex");
        assert_eq!(used["instanceId"], "codex_work");
        assert_eq!(used["authStatus"], "authenticated");
        assert!(used.get("note").is_none(), "{used}");
        assert_eq!(default_of(target).as_deref(), Some("codex_work"));
        let now = settings(target);
        assert_eq!(
            now.text_generation_model_selection, before.text_generation_model_selection,
            "the default model is provider.set_default's"
        );

        // A signed-out account is taken, and the answer says what that means.
        let out = on(host, use_args("codex_out", &format!("{host}-out")));
        let used = agent.ok("provider.use", out).await;
        assert_eq!(used["authStatus"], "unauthenticated", "{used}");
        let note = used["note"].as_str().unwrap();
        assert!(
            note.contains("signed out") && note.contains("skips"),
            "{note}"
        );
        assert_eq!(default_of(target).as_deref(), Some("codex_out"));

        // The first key answers what it did then, and does it no second time.
        agent.ok("provider.use", args).await;
        assert_eq!(default_of(target).as_deref(), Some("codex_out"));
        assert_eq!(
            settings(other),
            untouched,
            "{host} changed the other machine"
        );
    }
    world.close().await;
}

#[tokio::test]
async fn provider_update_names_pauses_and_orders_accounts_on_the_named_machine() {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    for t in [&world.a, &world.owners[b]] {
        add(t, "codex_work", None, true, signed_in()).await;
    }
    let agent = world.agent("full", "full-access").await;
    let (home, owner) = (&world.a.host, &world.owners[b].host);

    for (target, other, host) in [(owner, home, "device-b"), (home, owner, "local")] {
        let untouched = settings(other);
        let all = json!({
            "instanceId": "codex_work", "displayName": " Work ", "paused": true,
            "accountOrder": ["codex_work", "codex"], "codeMode": "off",
            "clientRequestId": format!("{host}-all"),
        });
        let changed = agent.ok("provider.update", on(host, all.clone())).await;
        assert_eq!(changed["alias"], "Work", "{changed}");
        assert_eq!(changed["paused"], true, "{changed}");
        assert_eq!(changed["accountOrder"], json!(["codex_work", "codex"]));
        assert_eq!(changed["codeMode"], "off");
        assert_eq!(changed["enabled"], true);
        let now = settings(target);
        assert_eq!(now.paused_accounts["codex"], ["codex_work"]);
        assert_eq!(now.provider_account_order["codex"], ["codex_work", "codex"]);
        let account = target.provider_registry().instance("codex_work").unwrap();
        assert_eq!(account.display_name.as_deref(), Some("Work"));

        // The codeMode change is checked again at once, so the next read of that machine does not wait for it.
        let list = agent.ok("provider.list", on(host, json!({})));
        let list = tokio::time::timeout(Duration::from_secs(8), list).await;
        list.expect("the list waits for a check that nobody started");

        // One field changes nothing else, and an empty name or order clears it.
        for (n, change) in [
            json!({"paused": false}),
            json!({"displayName": ""}),
            json!({"accountOrder": []}),
        ]
        .into_iter()
        .enumerate()
        {
            let mut args = on(host, change);
            args["instanceId"] = json!("codex_work");
            args["clientRequestId"] = json!(format!("{host}-{n}"));
            let one = agent.ok("provider.update", args).await;
            assert_eq!(one["codeMode"], "off", "{one}");
        }
        let now = settings(target);
        assert!(!now.paused_accounts.contains_key("codex"));
        assert!(!now.provider_account_order.contains_key("codex"));
        let account = target.provider_registry().instance("codex_work").unwrap();
        assert_eq!(account.display_name, None);
        // The answer of a used key comes back; nothing is paused again.
        agent.ok("provider.update", on(host, all)).await;
        assert!(!settings(target).paused_accounts.contains_key("codex"));
        assert_eq!(
            settings(other),
            untouched,
            "{host} changed the other machine"
        );
    }

    // Refused before anything runs.
    for args in [
        json!({"instanceId": "codex_work", "clientRequestId": "x1"}),
        json!({"instanceId": "codex_work", "displayName": "a\nb", "paused": true, "clientRequestId": "x2"}),
        json!({"instanceId": "codex_work", "displayName": "x".repeat(129), "clientRequestId": "x3"}),
        json!({"instanceId": "codex_work", "accountOrder": ["codex", "codex"], "clientRequestId": "x4"}),
    ] {
        agent
            .refused("provider.update", args, "invalid_params")
            .await;
    }
    assert!(!settings(home).paused_accounts.contains_key("codex"));
    world.close().await;
}

#[tokio::test]
async fn an_older_machine_takes_the_known_fields_and_refuses_the_new_ones_untouched() {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", false).await;
    add(&world.owners[b], "codex_work", None, true, signed_in()).await;
    let agent = world.agent("full", "full-access").await;
    let owner = &world.owners[b].host;
    let before = settings(owner);
    let account = || owner.provider_registry().instance("codex_work").unwrap();

    let old = json!({"instanceId": "codex_work", "codeMode": "off", "clientRequestId": "o"});
    let changed = agent.ok("provider.update", on("device-b", old)).await;
    assert_eq!(changed["codeMode"], "off", "{changed}");

    for (n, change) in [
        json!({"paused": true}),
        json!({"displayName": "Work"}),
        json!({"accountOrder": ["codex"]}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut args = on("device-b", change);
        args["instanceId"] = json!("codex_work");
        // Turning the account off as well must not happen when the rest is refused.
        args["enabled"] = json!(false);
        args["clientRequestId"] = json!(format!("n{n}"));
        let error = agent
            .refused("provider.update", args, "remote_outdated")
            .await;
        assert!(
            error["message"].as_str().unwrap().contains("Mac B"),
            "{error}"
        );
        assert!(error["details"].is_null(), "{error}");
    }
    let used = on("device-b", use_args("codex_work", "u"));
    agent.refused("provider.use", used, "remote_outdated").await;
    assert!(account().enabled);
    assert_eq!(account().display_name, None);
    assert_eq!(settings(owner), before);
    world.close().await;
}

#[tokio::test]
async fn an_update_that_stops_half_way_says_what_was_applied_and_keeps_its_key() {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    add(&world.owners[b], "codex_work", None, true, signed_in()).await;
    let agent = world.agent("full", "full-access").await;
    let owner = &world.owners[b].host;

    // One read, the order and the name arrive. Then the link breaks.
    world.fleet.fail_from_next(4);
    let args = on(
        "device-b",
        json!({
            "instanceId": "codex_work", "accountOrder": ["codex_work"], "displayName": "Work", "paused": true,
            "enabled": false, "clientRequestId": "half",
        }),
    );
    let answer = agent.call("provider.update", args.clone()).await;
    let error = &answer["error"];
    assert_eq!(error["reason"], "host_unavailable", "{answer}");
    assert_eq!(error["details"]["partialSideEffect"], true, "{answer}");
    assert_eq!(
        error["details"]["applied"],
        json!({"accountOrder": true, "displayName": true, "paused": false, "enabled": false}),
        "{answer}"
    );
    assert_eq!(error["details"]["cause"], "peer_unreachable");
    assert_eq!(error["details"]["machine"]["nodeId"], "device-b");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("accountOrder and displayName"),
        "{message}"
    );
    let account = owner.provider_registry().instance("codex_work").unwrap();
    assert_eq!(account.display_name.as_deref(), Some("Work"));
    assert!(account.enabled);
    assert!(!settings(owner).paused_accounts.contains_key("codex"));

    // The key stays taken: neither the same call nor another one runs under it.
    world.fleet.fail_from_next(0);
    agent
        .refused("provider.update", args, "outcome_unknown")
        .await;
    let other = json!({"instanceId": "codex", "codeMode": "off", "clientRequestId": "half"});
    agent
        .refused("provider.update", other, "idempotency_mismatch")
        .await;
    world.close().await;
}

fn row<'a>(providers: &'a Value, id: &str) -> &'a Value {
    providers
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["providerInstanceId"] == id)
        .unwrap_or_else(|| panic!("no {id} in {providers}"))
}

#[tokio::test]
async fn the_list_describes_each_account_without_naming_its_email() {
    const MAIL: &str = "jun.work@example.com";
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    for t in [&world.a, &world.owners[b]] {
        let auth =
            json!({"status": "authenticated", "type": "chatgpt", "email": MAIL, "label": MAIL});
        add(
            t,
            "codex_mail",
            Some("Work (jun.work@example.com)"),
            true,
            auth,
        )
        .await;
        let key = json!({"status": "authenticated", "type": "apiKey"});
        add(t, "codex_key", Some("Key"), true, key).await;
        add(
            t,
            "codex_out",
            None,
            true,
            json!({"status": "unauthenticated"}),
        )
        .await;
        for edit in [
            json!({"kind": "set_default", "instanceId": "codex_key"}),
            json!({"kind": "set_paused", "instanceId": "codex_mail", "paused": true}),
        ] {
            let key = edit["kind"].clone();
            let frame = json!({
                "type": "patch_provider_accounts", "reqId": key, "clientRequestId": key,
                "driver": "codex", "edit": edit,
            });
            let frame = serde_json::from_value(frame).unwrap();
            t.host.command(frame).await.unwrap();
        }
    }
    let agent = world.agent("full", "full-access").await;
    for args in [json!({}), json!({"host": "device-b"})] {
        let list = agent.ok("provider.list", args.clone()).await;
        assert!(!list.to_string().contains("jun.work"), "{args}: {list}");
        let rows = &list["providers"];
        let facts = |id: &str| {
            let r = row(rows, id);
            json!([
                r["slotNumber"],
                r["alias"],
                r["accountType"],
                r["isDriverDefault"],
                r["paused"]
            ])
        };
        assert_eq!(
            facts("codex"),
            json!([1, null, "oauth", false, false]),
            "{args}"
        );
        let masked = "Work (j\u{2022}\u{2022}\u{2022}@example.com)";
        assert_eq!(
            row(rows, "codex_mail")["accountName"],
            "j\u{2022}\u{2022}\u{2022}@example.com",
            "{args}"
        );
        assert_eq!(row(rows, "codex_out")["accountName"], Value::Null, "{args}");
        assert_eq!(
            facts("codex_mail"),
            json!([2, masked, "oauth", false, true]),
            "{args}"
        );
        assert_eq!(
            facts("codex_key"),
            json!([3, "Key", "apikey", true, false]),
            "{args}"
        );
        assert_eq!(
            facts("codex_out"),
            json!([4, null, "other", false, false]),
            "{args}"
        );

        let paused = row(rows, "codex_mail");
        assert_eq!(
            paused["accountHealth"],
            json!({
                "status": "closed", "closedReason": "paused", "cooldownUntil": null, "cooldownBucket": null,
                "duplicateOfInstanceId": null, "appealUrl": null,
                "diagnosticReason": paused["accountHealth"]["diagnosticReason"],
            }),
            "{args}"
        );
        assert_eq!(paused["canRunChildTask"], false);
        assert!(
            paused["constraints"].to_string().contains("paused"),
            "{paused}"
        );
        assert_eq!(row(rows, "codex_key")["canRunChildTask"], true);
        assert!(row(rows, "codex_key")["credits"].is_null());
    }
    world.close().await;
}

#[tokio::test]
async fn the_list_of_all_machines_survives_dead_and_older_ones() {
    const SECRET: &str = "owner-only-secret-value-123456";
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    let c = world.add_owner("device-c", false).await;
    for owner in [b, c] {
        let t = &world.owners[owner];
        add(t, "codex_work", Some("me@example.com"), true, signed_in()).await;
    }
    let secret = json!({
        "type": "set_provider_instance", "reqId": "s", "clientRequestId": "s", "instanceId": "codex_env",
        "driver": "codex", "enabled": true, "displayName": format!("Has {SECRET}"),
        "environment": [{"name": "OWNER_KEY", "value": SECRET}],
    });
    let secret = serde_json::from_value(secret).unwrap();
    world.owners[b].host.command(secret).await.unwrap();
    world.link("device-d", Link::Old);
    world.link("device-e", Link::Hanging);
    for n in 10..30 {
        world.link(&format!("device-{n}"), Link::Dead);
    }
    let agent = world.agent("full", "full-access").await;

    let both = json!({"allHosts": true, "host": "device-b"});
    agent.refused("provider.list", both, "invalid_params").await;

    let began = Instant::now();
    let list = agent.ok("provider.list", json!({"allHosts": true})).await;
    let took = began.elapsed();
    assert!(took < Duration::from_secs(16), "took {took:?}");
    let most = world.fleet.most_dialing.load(Ordering::SeqCst);
    assert!((2..=8).contains(&most), "{most} machines at once");

    let text = list.to_string();
    assert!(
        !text.contains("me@example.com") && !text.contains(SECRET),
        "{text}"
    );
    assert!(list.get("providers").is_none(), "{list}");
    let machines = list["machines"].as_array().unwrap();
    assert_eq!(machines.len(), 25, "{list}");
    assert_eq!(
        machines[0]["machine"]["nodeId"], "device-a",
        "this machine is first"
    );
    let of = |device: &str| {
        let found = machines.iter().find(|m| m["machine"]["nodeId"] == device);
        found.unwrap_or_else(|| panic!("no {device} in {list}"))
    };
    for device in ["device-a", "device-b", "device-c"] {
        assert_eq!(of(device)["status"], "ok", "{}", of(device));
        assert_eq!(
            row(&of(device)["providers"], "codex")["isDriverDefault"],
            true
        );
    }
    for device in ["device-b", "device-c"] {
        let account = row(&of(device)["providers"], "codex_work");
        assert_eq!(account["alias"], "m\u{2022}\u{2022}\u{2022}@example.com");
        assert_eq!(
            account["models"],
            json!([]),
            "a list of machines names no models"
        );
        assert_eq!(account["omittedModels"], 1);
    }
    for (device, reason) in [
        ("device-10", "peer_unreachable"),
        ("device-d", "remote_outdated"),
        ("device-e", "timeout"),
    ] {
        let failed = of(device);
        assert_eq!(failed["status"], "error", "{failed}");
        assert_eq!(failed["reason"], reason, "{failed}");
        assert!(failed["message"].is_string(), "{failed}");
        assert!(failed.get("providers").is_none(), "{failed}");
    }

    world
        .fleet
        .links
        .lock()
        .unwrap()
        .retain(|d, _| d == "device-b");
    let found = json!({"allHosts": true, "search": "gpt-a"});
    let list = agent.ok("provider.list", found).await;
    let far = row(&list["machines"][1]["providers"], "codex_work");
    assert_eq!(
        far["models"][0]["id"], "gpt-a",
        "a search names the models: {far}"
    );
    world.close().await;
}

fn sign_in_state(instance: &str, phase: &str) -> Value {
    json!({
        "instanceId": instance, "phase": phase, "flowId": "flow-1", "authorizationUrl": null,
        "expiresAt": null, "message": null,
    })
}

/// codex_main uses the account that the next sign-in on codex_new ends on.
async fn one_account_twice(t: &TestHost) {
    let account = json!({
        "status": "authenticated", "type": "chatgpt", "email": "me@example.com", "workspaceId": "acc-1",
    });
    add(
        t,
        "codex_main",
        Some("Main me@example.com"),
        true,
        account.clone(),
    )
    .await;
    add(
        t,
        "codex_new",
        None,
        true,
        json!({"status": "unauthenticated"}),
    )
    .await;
    t.fake.set_probe_for("codex_new", Ok(probe(account)));
    let method = json!({"id": "key", "name": "Key", "description": null, "type": "agent"});
    let start = sign_in_state("codex_new", "succeeded");
    t.fake.set_provider_setup(
        Some((
            vec![serde_json::from_value(method).unwrap()],
            serde_json::from_value(start).unwrap(),
        )),
        None,
    );
}

#[tokio::test]
async fn a_sign_in_to_an_account_of_another_entry_answers_duplicate_account() {
    let mut world = World::new().await;
    let b = world.add_owner("device-b", true).await;
    one_account_twice(&world.a).await;
    one_account_twice(&world.owners[b]).await;
    let agent = world.agent("full", "full-access").await;
    for host in ["local", "device-b"] {
        let args = json!({"instanceId": "codex_new", "clientRequestId": format!("in-{host}")});
        let error = agent
            .refused(
                "provider.login",
                on(host, args.clone()),
                "duplicate_account",
            )
            .await;
        assert_eq!(error["code"], "conflict", "{error}");
        assert_eq!(error["retryable"], false);
        assert_eq!(error["details"]["instanceId"], "codex_main", "{error}");
        let alias = "Main m\u{2022}\u{2022}\u{2022}@example.com";
        assert_eq!(error["details"]["alias"], alias, "{error}");
        assert_eq!(error["details"]["flowId"], "flow-1");
        assert!(!error.to_string().contains("me@example.com"), "{error}");
        // The key replays the answer, and a status read names the same entry.
        agent
            .refused("provider.login", on(host, args), "duplicate_account")
            .await;
        let status = json!({"instanceId": "codex_new", "action": "status", "clientRequestId": format!("st-{host}")});
        let status = agent.ok("provider.login", on(host, status)).await;
        assert_eq!(status["phase"], "failed", "{status}");
        assert_eq!(status["failure"]["reason"], "duplicate_account", "{status}");
        assert_eq!(status["failure"]["instanceId"], "codex_main");
    }
    world.close().await;
}

#[tokio::test]
async fn a_sign_in_check_does_not_hold_up_the_run_and_its_end_is_the_answer() {
    let world = World::new().await;
    one_account_twice(&world.a).await;
    let other = json!({
        "status": "authenticated", "type": "chatgpt", "email": "you@example.com", "workspaceId": "acc-2",
    });
    world.a.fake.set_probe_for("codex_new", Ok(probe(other)));
    let agent = Arc::new(world.agent("full", "full-access").await);
    let held = world.a.fake.hold_probes();
    let signing_in = tokio::spawn({
        let agent = Arc::clone(&agent);
        async move {
            let args = json!({"instanceId": "codex_new", "clientRequestId": "in"});
            agent.ok("provider.login", args).await
        }
    });
    let mut list = goat2_host::api::WsHost::watch_providers(&world.a.host);
    let checking = list.wait_for(|list| {
        list.as_ref().is_some_and(|rows| {
            let mut flows = rows.iter().filter_map(|row| row.auth_flow.as_ref());
            flows.any(|flow| json!(flow.phase) == "verifying")
        })
    });
    let checking = tokio::time::timeout(Duration::from_secs(10), checking).await;
    checking.expect("the check did not begin").unwrap();
    // Another write of the same run gets the run's lock while the sign-in is checked.
    let change = json!({"instanceId": "codex_main", "codeMode": "off", "clientRequestId": "p"});
    let write = agent.ok("provider.update", change);
    let write = tokio::time::timeout(Duration::from_secs(8), write).await;
    write.expect("the sign-in check held the run's lock");
    assert!(!signing_in.is_finished(), "answered before the check ended");
    held.release();
    let ended = tokio::time::timeout(Duration::from_secs(10), signing_in).await;
    let ended = ended
        .expect("the end of the check was not noticed")
        .unwrap();
    assert_eq!(ended["phase"], "succeeded", "{ended}");
    assert_eq!(ended["flowId"], "flow-1");
    world.close().await;
}
