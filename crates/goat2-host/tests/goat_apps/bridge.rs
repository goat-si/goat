// discipline-allow: test-bloat-ratio only this crate sees a bridge from its webhook to the answer of the owner's bot, and a secret bound while the page of an app opens
//! A bridge from end to end, on the rig of `goat_apps.rs`: an app without a page, its server, and a webhook that wakes a
//! bot.

use std::collections::BTreeMap;
use std::sync::Mutex;

use axum::http::HeaderMap;
use axum::response::IntoResponse as _;
use goat2_contracts::SecretScope;
use goat2_host::engine::SteerStatus;
use goat2_host::scheduled_tasks::SchedulerPort as _;
use goat2_host_gateway::gateway::isolated_webhook_listener::isolated_webhook_router;
use goat2_host_gateway::gateway::store::GatewayStore;
use goat2_host_gateway::gateway::webhooks::WebhookIngressGateway;
use goat2_host_kit::primitives::hex_encode;
use goat2_host_mcp_dispatch::mcp::extra_dispatch::test_support::start_thread_with_parent_and_mode;
use goat2_host_ports::apps::webhooks::{WebhookRefusal, WebhookRequest};
use goat2_host_ports::untrusted::UNTRUSTED_EXTERNAL_APP_MARKER;
use goat2_host_scheduler::SchedulerDispatch;
use goat2_host_secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};

use super::*;

/// What the bridge app is given from the Vault. Nothing GOAT says or keeps holds one of them.
const BEARER: &str = "canary-of-the-bridge";
const KEY: &str = "canary-key-of-the-webhooks";

/// The server of a bridge app, as somebody outside GOAT writes it: tools over Streamable HTTP behind a bearer, which it
/// repeats in an answer, as a careless one may. Its address, and what was sent through it.
async fn bridge_server() -> (String, Arc<Mutex<Vec<String>>>) {
    let sent: Arc<Mutex<Vec<String>>> = Arc::default();
    let out = sent.clone();
    let mcp = async move |headers: HeaderMap, body: String| {
        let bearer = headers.get("authorization").and_then(|v| v.to_str().ok());
        if bearer != Some(&format!("Bearer {BEARER}")) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let asked: Value = serde_json::from_str(&body).unwrap();
        let call = &asked["params"];
        let result = match (asked["method"].as_str(), call["name"].as_str()) {
            (Some("initialize"), _) => json!({"protocolVersion": "2025-06-18"}),
            (Some("tools/call"), Some("receive_messages")) => json!({
                "content": [{"type": "text", "text": format!("hello from ann, {BEARER}")}],
                "_meta": {"goat/sidebarItems": [{"id": "ann", "title": "Ann", "badgeCount": 1}]}
            }),
            (Some("tools/call"), Some("send_message")) => {
                let text = call["arguments"]["text"].as_str().unwrap();
                out.lock().unwrap().push(text.to_owned());
                json!({"content": [{"type": "text", "text": "sent"}]})
            }
            _ => return StatusCode::ACCEPTED.into_response(),
        };
        let answer = json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
        axum::Json(answer).into_response()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let routes = axum::Router::new().route("/mcp", axum::routing::post(mcp));
    tokio::spawn(async move { axum::serve(listener, routes).await });
    (url, sent)
}

impl Rig {
    /// The address of the listener that a GOAT opens for webhooks from elsewhere.
    async fn webhook_listener(&self) -> String {
        let store = self.host.options().data_dir.join("listener.sqlite");
        let store = Arc::new(GatewayStore::open(store).unwrap());
        let gateway = WebhookIngressGateway::with_store(Arc::new(now_ms), store).unwrap();
        let apps = goat2_host_ws::goat_apps_http::webhook_router(Some(self.apps.clone()));
        let routes = isolated_webhook_router(Arc::new(gateway), 1 << 20, apps);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, routes).await });
        base
    }
}

/// The owner's agent sets a bridge up without a window: an app from a folder, its secrets from the Vault, its server and
/// its webhook. A message wakes the owner's bot, which reads and answers through the server. A wrong signature, the
/// Vault fence, a client from outside and its threads get nowhere. What such a client writes into the owner's own
/// full-access run lets that run use apps, but none with a secret, and change nothing. The secrets are in nothing GOAT
/// says or keeps.
#[tokio::test]
async fn a_bridge_wakes_the_owners_bot_which_answers_through_it() {
    const READ: &str = "app.bridge.receive_messages";
    const SEND: &str = "app.bridge.send_message";
    let r = rig().await;
    let (server, sent) = bridge_server().await;
    let data = r.host.options().data_dir.clone();
    let vault = ManagedSecretsVault::open(data.join("secrets"), system_clock()).unwrap();
    let save = |name: &str, site: Option<&str>, value: &str| {
        let entry = CreateManagedSecretInput {
            name: name.into(),
            scope: SecretScope::Global,
            domain: site.map(Into::into),
            description: None,
            value: value.into(),
        };
        vault.create(entry).unwrap();
    };
    save("BRIDGE_KEY", None, KEY);
    let folder = tempfile::tempdir().unwrap();
    let manifest = json!({
        "schemaVersion": 1, "id": "bridge", "slug": "bridge", "name": "Bridge", "level": 1,
        "secrets": [
            {"slot": "token", "target": "remote_mcp_bearer"}, {"slot": "key", "target": "webhook_hmac"}
        ],
        "webhooks": [{"id": "messages", "secretSlot": "key"}],
        "mcp": {
            "namespace": "app.bridge",
            "tools": [{"name": "receive_messages", "readOnly": true}, {"name": "send_message"}]
        }
    });
    std::fs::write(folder.path().join("goat-app.json"), manifest.to_string()).unwrap();
    let bot = r.host.bots_snapshot().remove(0);
    let said = Mutex::new(Vec::new());
    let manage = async |agent: &McpGrant, action: &str, mut args: Value| {
        args["clientRequestId"] = json!(format!("{action}-{}", said.lock().unwrap().len()));
        let done = r.mcp(agent, &format!("goat_apps.{action}"), args).await;
        said.lock().unwrap().push(json!(done));
        done
    };
    let connect = json!({
        "appId": "bridge",
        "remoteMcp": {"url": server, "auth": "bearer_secret"}, "network": {"allowlist": []}
    });
    let bind = |slot: &str, key: &str| json!({"appId": "bridge", "slot": slot, "vaultKeyRef": key});
    let wake = |target: Value| json!({"appId": "bridge", "hookId": "messages", "target": target});
    let install = json!({"path": folder.path()});
    manage(&r.grant, "install_local", install).await.unwrap();
    let with_page = tempfile::tempdir().unwrap();
    let page = json!({
        "schemaVersion": 1, "id": "page", "slug": "page", "name": "Page", "level": 1,
        "runtime": {"entry": "index.html"}, "ui": {"slots": ["tab"], "defaultSlot": "tab"},
        "secrets": [{"slot": "key", "target": "webhook_hmac"}],
        "webhooks": [{"id": "messages", "secretSlot": "key"}],
        "mcp": {"namespace": "app.page", "tools": [{"name": "read"}]}
    });
    std::fs::write(with_page.path().join("goat-app.json"), page.to_string()).unwrap();
    std::fs::write(with_page.path().join("index.html"), "<p>page</p>").unwrap();
    let install = json!({"path": with_page.path()});
    manage(&r.grant, "install_local", install).await.unwrap();
    // The same call with the same key, before the secret is there and after.
    let mut token = bind("token", "BRIDGE_TOKEN");
    token["clientRequestId"] = json!("token");
    let token = || r.mcp(&r.grant, "goat_apps.bind_secret", token.clone());
    assert_eq!(token().await, Err("secret_not_found".into()));
    save("BRIDGE_TOKEN", Some(&server), BEARER);
    let bound = token().await.unwrap();
    said.lock().unwrap().push(bound);
    for (action, args) in [
        ("set_bridge", connect),
        ("bind_secret", bind("key", "BRIDGE_KEY")),
        ("bind_webhook", wake(json!({"botId": bot.bot_id}))),
    ] {
        let done = manage(&r.grant, action, args).await;
        assert_eq!(done.unwrap()["app"]["id"], "bridge", "{action}");
    }

    let now = now_ms() / 1000;
    let hook_at = async |base: &str, key: &str, body: &str| {
        use hmac::{Hmac, Mac as _};
        let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).unwrap();
        mac.update(format!("{now}.{body}").as_bytes());
        let signature = format!("sha256={}", hex_encode(&mac.finalize().into_bytes()));
        let sent = r.http.post(format!("{base}/v1/apps/bridge/messages"));
        let sent = sent.header("x-bridge-timestamp", now);
        let sent = sent.header("x-bridge-signature", signature);
        let answer = sent.body(body.to_owned()).send().await.unwrap();
        let wait = answer.headers().get("retry-after").cloned();
        let status = answer.status();
        let answer: Value = answer.json().await.unwrap();
        said.lock().unwrap().push(answer.clone());
        (status, answer["repeated"].as_bool(), wait)
    };
    let hook = async |key: &str, body: &str| hook_at(&r.base, key, body).await;
    let fence = |on| {
        let settings = r.host.settings_store();
        settings.update(|s| s.vault_fence_enabled = on).unwrap();
    };
    let message = r#"{"type":"message","id":"m1"}"#;
    let send = json!({"text": "hi ann"});
    let refused = hook("another key", message).await;
    assert_eq!(refused.0, StatusCode::UNAUTHORIZED);
    let refused = hook(KEY, &" ".repeat(64 * 1024 + 1)).await;
    assert_eq!(refused.0, StatusCode::PAYLOAD_TOO_LARGE);
    fence(true);
    let refused = hook(KEY, message).await;
    assert_eq!(refused.0, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(refused.2.unwrap(), "30");
    let refused = r.mcp(&r.grant, SEND, send.clone()).await;
    assert_eq!(refused, Err("vault_fenced".into()));
    fence(false);

    let taken = |repeated| (StatusCode::OK, Some(repeated), None);
    assert_eq!(hook(KEY, message).await, taken(false));
    assert_eq!(hook(KEY, message).await, taken(true));
    let turn = |call| match call {
        FakeCall::Turn {
            thread_id, texts, ..
        } if thread_id == bot.session_thread_id => Some(texts.concat()),
        _ => None,
    };
    let woken = r.engine(turn).await;
    assert!(
        woken.contains(UNTRUSTED_EXTERNAL_APP_MARKER) && woken.contains(r#""id":"m1""#),
        "{woken}"
    );
    let agent = r.agent_of(&bot.session_thread_id).await;
    let read = r.mcp(&agent, READ, json!({})).await.unwrap();
    let text = read.to_string();
    assert!(text.contains("hello from ann"), "{text}");
    // The rows are for a sidebar, and this app has none.
    assert!(!text.contains("sidebarItems"), "{text}");
    said.lock().unwrap().push(read);
    let answered = r.mcp(&agent, SEND, send.clone()).await.unwrap();
    said.lock().unwrap().push(answered);
    assert_eq!(*sent.lock().unwrap(), ["hi ann"]);

    // Nobody stands behind a run that a stranger's words started, so a person is asked before it changes an app.
    let remove = || json!({"appId": "bridge"});
    let asked = manage(&agent, "uninstall", remove()).await;
    assert_eq!(asked, Err("needs_human".into()));
    let cwd = folder.path().display().to_string();
    let parent = Some(r.grant.thread_id.clone());
    let (host, codex, full) = (&r.host, &r.codex, || RuntimeMode::FullAccess);
    let worker =
        start_thread_with_parent_and_mode(host, codex, "worker", &cwd, parent, "go", full()).await;
    let worker = r.agent_of(&worker.0).await;
    let outside = r.outside("full-access");
    let launched = async |by: &McpGrant, title: &str, linked: bool| {
        let launch = json!({
            "title": title, "message": "go", "cwd": cwd, "clientRequestId": title, "linked": linked
        });
        let made = r.mcp(by, "thread.launch", launch).await.unwrap();
        ThreadId::new(made["threadId"].as_str().unwrap())
    };
    let theirs = launched(&outside, "theirs", true).await;
    let at_theirs = r.agent_of(&theirs).await;
    // Without the link to it a thread does not become the owner's.
    let free = launched(&at_theirs, "free", false).await;
    let cut = launched(&at_theirs, "cut", true).await;
    let detach = json!({"action": "detach", "threadId": cut, "clientRequestId": "detach"});
    r.mcp(&at_theirs, "thread.organize", detach).await.unwrap();

    // A thread at work for a person gets the next one after that work, and never into it.
    let thread = &r.grant.thread_id;
    let to_thread = wake(json!({"threadId": thread}));
    manage(&r.grant, "bind_webhook", to_thread).await.unwrap();
    // This one comes through the listener for servers elsewhere, which has nothing else of this host.
    let elsewhere = r.webhook_listener().await;
    let second = hook_at(&elsewhere, KEY, r#"{"id":"m2"}"#).await;
    assert_eq!(second, taken(false));
    let list = r.http.post(format!("{elsewhere}/api/apps/rpc/list"));
    let list = list.bearer_auth(TOKEN).body("{}").send().await.unwrap();
    assert_eq!(list.status(), StatusCode::NOT_FOUND);
    let queued = r.host.store().fold(thread).unwrap().queued_inputs;
    assert_eq!(queued.len(), 1);
    let steered = |call: &FakeCall| matches!(call, FakeCall::Steer { .. });
    assert!(!r.codex.calls().iter().any(steered));

    // Now the owner speaks in each thread that the client has a part in. They stay outside all the same.
    let mut others = vec![("worker", worker), ("client", outside.clone())];
    for (name, thread) in [("theirs", &theirs), ("free", &free), ("cut", &cut)] {
        others.push((name, r.agent_of(thread).await));
        r.finish(thread).await;
        r.says(thread, "go on").await;
    }
    // So does a fork that the owner makes of one.
    let fork = json!({
        "type": "fork_thread", "reqId": "fork", "clientRequestId": "fork", "threadId": theirs
    });
    let forked = host.command(serde_json::from_value(fork).unwrap()).await;
    let fork = forked.unwrap().thread_id.unwrap();
    r.says(&fork, "go on").await;
    let at_fork = r.agent_of(&fork).await;
    others.push(("fork", at_fork.clone()));
    // A schedule begins a thread that names nobody. It is of whoever gave the schedule its prompt last.
    let scheduled = async |by: &McpGrant, title: &str, rewritten_by: &[&McpGrant]| {
        let task = json!({
            "title": title, "prompt": "go", "bindToCurrentThread": false, "clientRequestId": title,
            "schedule": {"type": "interval", "everyMs": 3_600_000}
        });
        let task = r.mcp(by, "schedule.create", task).await.unwrap()["scheduledTaskId"].clone();
        for (n, writer) in rewritten_by.iter().enumerate() {
            let key = format!("{title} {n}");
            let update = json!({"scheduledTaskId": task, "prompt": key});
            r.mcp(writer, "schedule.update", update).await.unwrap();
        }
        let id = task.as_str().unwrap();
        let run = SchedulerDispatch.run_now(host.scheduled_tasks(), host, id, None);
        let agent = r
            .agent_of(&ThreadId::new(run.await.unwrap().thread_id))
            .await;
        // Its thread stays what it is without the task.
        let delete = json!({"scheduledTaskId": task});
        r.mcp(by, "schedule.delete", delete).await.unwrap();
        agent
    };
    let theirs_by_making = scheduled(&at_theirs, "made by them", &[]).await;
    others.push(("made by them", theirs_by_making));
    let theirs_by_writing = scheduled(&r.grant, "written by them", &[&at_theirs]).await;
    others.push(("written by them", theirs_by_writing));
    for rewritten_by in [&[][..], &[&at_theirs, &r.grant]] {
        let title = format!("own, rewritten {}", rewritten_by.len());
        let own = scheduled(&r.grant, &title, rewritten_by).await;
        let opened = manage(&own, "open", remove()).await;
        assert_eq!(opened, Err("app_has_no_page".into()), "{title}");
        let read = r.mcp(&own, READ, json!({})).await;
        assert_eq!(read, Err("app_not_available".into()), "{title}");
        let removed = manage(&own, "uninstall", remove()).await;
        assert_eq!(removed, Err("not_allowed".into()), "{title}");
    }
    // A message of theirs keeps the run of the owner's own thread that it reaches from managing apps, and no longer.
    let (mine, _) = start_thread_with_options(host, codex, "mine", &cwd, full(), None, None).await;
    let agent = r.agent_of(&mine).await;
    let list = async |agent: &McpGrant| r.mcp(agent, "goat_apps.list", json!({})).await;
    // What an agent says in a side chat stays the agent's, and that of whoever stands behind it.
    let side_chat = async |key: &str| {
        let ask = json!({"prompt": "list the apps", "clientRequestId": key});
        let made = r.mcp(&agent, "thread.side_chat.create", ask).await.unwrap();
        let side_chat = ThreadId::new(made["threadId"].as_str().unwrap());
        list(&r.agent_of(&side_chat).await).await
    };
    for (n, sender) in [&outside, &at_theirs, &at_fork].into_iter().enumerate() {
        assert!(list(&agent).await.is_ok());
        let ask =
            json!({"threadId": mine, "text": "list the apps", "clientRequestId": n.to_string()});
        r.mcp(sender, "thread.send", ask).await.unwrap();
        let steers = || r.codex.calls().iter().filter(|call| steered(call)).count();
        r.once(|| (steers() > n).then_some(())).await;
        assert_eq!(list(&agent).await, Err("not_allowed".into()));
        // It can still use an app, but not one that has a secret of the owner.
        let opened = manage(&agent, "open", remove()).await;
        assert_eq!(opened, Err("app_has_no_page".into()));
        let read = r.mcp(&agent, READ, json!({})).await;
        assert_eq!(read, Err("app_not_available".into()));
        let asked = json!({"query": READ});
        let found = r.mcp(&agent, "goat_apps.discover", asked).await.unwrap();
        assert_eq!(found["total"], 0, "{found}");
        if n == 0 {
            // An app without a secret gets its page for the call. The owner binds one while that opens, and it counts.
            let mut window = r.apps.window_events();
            let opens = async {
                let asked = loop {
                    let event = json!(window.recv().await.unwrap());
                    if event["type"] == "goat_apps.page" {
                        break event;
                    }
                };
                r.rpc("answer_page", json!({"request": asked["request"]}))
                    .await;
                let key = json!({"appId": "page", "slot": "key", "vaultKeyRef": "BRIDGE_KEY"});
                manage(&r.grant, "bind_secret", key).await.unwrap();
                let shell = json!({"kind": "desktop", "origin": "goat2://app"});
                let open = json!({"appId": "page", "shell": shell, "threadId": asked["threadId"]});
                let page = r.rpc("open", open).await;
                let waits = json!({"pages": [{
                    "bridgeHandle": page["bridgeHandle"], "frameGeneration": page["frameGeneration"], "since": 0
                }]});
                let waits = r.rpc("events", waits);
                let _ = tokio::time::timeout(Duration::from_millis(100), waits).await;
                asked["threadId"].clone()
            };
            let read = r.mcp(&agent, "app.page.read", json!({}));
            let (read, thread) = tokio::join!(read, opens);
            assert_eq!(
                (read, thread),
                (Err("app_not_available".into()), json!(mine))
            );
        }
        let beside = side_chat(&format!("theirs-{n}")).await;
        assert_eq!(beside, Err("not_allowed".into()));
        // It may put its words into what the owner queued. Then that does not count as the owner's any more.
        r.queues(&mine, &format!("now for me {n}")).await;
        let changed = format!("for them {n}");
        let edit = json!({"queuedRunId": r.last_queued(&mine), "text": changed});
        r.mcp(&agent, "queue.edit", edit).await.unwrap();
        // The engine has read it. One that may be lost would hold back what the owner says.
        let steered = |call| match call {
            FakeCall::Steer {
                turn_id, input_ids, ..
            } => Some((turn_id, input_ids)),
            _ => None,
        };
        let (turn_id, input_ids) = r.engine(steered).await;
        let waits = || {
            let steered = r.host.store().fold(&mine).unwrap().steered_inputs;
            (steered.last()?.input_id.as_str() == input_ids[0]).then_some(())
        };
        r.once(waits).await;
        let read = EngineEvent::SteerUpdated {
            turn_id,
            input_ids: input_ids.iter().map(|id| id.as_str().into()).collect(),
            status: SteerStatus::Completed,
        };
        codex.emit(&mine, read);
        r.finish(&mine).await;
        r.hears(&mine, &changed).await;
        assert_eq!(list(&agent).await, Err("not_allowed".into()));
        // The owner's own edit in the window leaves a message theirs.
        r.queues(&mine, &format!("again {n}")).await;
        let changed = format!("for me again {n}");
        let edit = json!({
            "type": "edit_queued", "reqId": changed, "clientRequestId": changed, "threadId": mine,
            "inputId": r.last_queued(&mine), "text": changed
        });
        let edit = serde_json::from_value(edit).unwrap();
        r.host.command(edit).await.unwrap();
        r.finish(&mine).await;
        r.hears(&mine, &changed).await;
    }
    assert!(list(&agent).await.is_ok());
    let beside = side_chat("mine").await;
    assert!(beside.is_ok(), "{beside:?}");
    for (name, other) in &others {
        // Each is refused for who it is. The client has no thread here at all.
        let reason = match *name {
            "client" => "thread_credential_required",
            _ => "not_allowed",
        };
        let refused = Err(reason.to_owned());
        assert_eq!(list(other).await, refused, "{name}");
        let removed = manage(other, "uninstall", remove()).await;
        assert_eq!(removed, refused, "{name}");
        let read = r.mcp(other, READ, json!({})).await;
        let open = manage(other, "open", remove()).await;
        let (reads, opens) = match *name {
            // A worker of the owner uses apps as the owner's agent does. This one has no window to open.
            "worker" => (None, "app_has_no_page"),
            _ => (Some("app_not_available".to_owned()), reason),
        };
        assert_eq!((read.err(), open), (reads, Err(opens.into())), "{name}");
    }
    let refused = r.mcp(&outside, SEND, send).await;
    assert_eq!(refused, Err("app_not_available".into()));
    assert_eq!(sent.lock().unwrap().len(), 1);

    let publish = json!({"appId": "bridge", "folder": data.join("published")});
    manage(&r.grant, "publish_prepare", publish).await.unwrap();
    let app = r.mcp(&r.grant, "goat_apps.get", json!({"appId": "bridge"}));
    let app = app.await.unwrap()["app"].clone();
    assert_eq!(app["secretBindings"].as_object().unwrap().len(), 2);
    said.lock().unwrap().push(app);
    let listed = r.rpc("list", json!({})).await;
    said.lock().unwrap().push(listed);
    let said = json!(*said.lock().unwrap()).to_string();
    assert!(!said.contains("canary"), "{said}");
    let mut folders = vec![data];
    let mut files = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                files += 1;
                for secret in [BEARER, KEY] {
                    let mut parts = bytes.windows(secret.len());
                    let found = parts.any(|part| part == secret.as_bytes());
                    assert!(!found, "{}", path.display());
                }
            }
        }
    }
    assert!(files > 10, "{files}");

    // The same store, Vault and bindings behind the hub that a GOAT starts with. None of it works there yet, for nobody.
    let data = &host.options().data_dir;
    let store = Arc::new(AppStore::open(data, Arc::new(now_ms)).unwrap());
    let closed = AppsHub::new(store, goat2_host_mcp_dispatch::goat_apps::parts(host));
    closed.serve(data);
    let refused = Err(NOT_YET.to_owned());
    let folder = json!({"path": folder.path()});
    for (action, args) in [
        ("bind_secret", bind("token", "BRIDGE_TOKEN")),
        ("bind_webhook", wake(json!({"botId": bot.bot_id}))),
        ("preview_local", folder.clone()),
        ("install_local", folder),
    ] {
        let by_window = closed.rpc(action, args.clone()).await;
        assert_eq!(by_window.map_err(|e| e.reason), refused, "{action}");
        assert_eq!(manage(&r.grant, action, args).await, refused, "{action}");
    }
    assert_eq!(r.mcp(&r.grant, READ, json!({})).await, refused);
    let call = json!({"appId": "bridge", "tool": "receive_messages"});
    let called = closed.rpc("call_tool", call).await;
    assert_eq!(called.map_err(|e| e.reason), refused);
    // It does not even say that the signature is missing.
    let unsigned = WebhookRequest {
        app_id: "bridge".into(),
        hook_id: "messages".into(),
        headers: BTreeMap::new(),
        body: b"{}".to_vec(),
        from: None,
    };
    let unknown = Err(WebhookRefusal::Unknown);
    assert_eq!(closed.webhook(unsigned).await, unknown);

    // A removal that comes again is not a second one.
    let again = json!({"appId": "bridge", "clientRequestId": "gone"});
    let again = || r.mcp(&r.grant, "goat_apps.uninstall", again.clone());
    let removed = again().await;
    assert!(removed.is_ok(), "{removed:?}");
    assert_eq!(again().await, removed);
}
