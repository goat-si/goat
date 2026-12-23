//! #7089. A new laptop takes the place of an old one: asked for over the local HTTP route, carried out
//! over the production Fleet Hub RPC with standby copies off, as on every new installation.
use super::*;
use goat2_control::state::HubState;
use goat2_host_ws::{account_http, http_guard::HttpGuard};

const TOKEN: &str = "replace-token";

/// The account routes of one desktop, as its own window reaches them.
struct Window {
    base: String,
    _server: tokio::task::JoinSet<()>,
}

impl Window {
    async fn open(desktop: &Desktop) -> Self {
        let app = account_http::router_with_host(
            desktop.dir.path().into(),
            Some(Arc::new(desktop.host.clone())),
            TOKEN.into(),
            HttpGuard::for_server(0),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!(
            "http://{}/api/account/replace-device",
            listener.local_addr().unwrap()
        );
        let mut server = tokio::task::JoinSet::new();
        server.spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            _server: server,
        }
    }

    async fn send(&self, request: reqwest::RequestBuilder) -> Value {
        let response = request.bearer_auth(TOKEN).send().await.unwrap();
        assert!(response.status().is_success(), "{}", response.status());
        response.json().await.unwrap()
    }

    async fn arm(&self, body: Value) -> Value {
        let url = format!("{}/arm", self.base);
        self.send(reqwest::Client::new().post(url).body(body.to_string()))
            .await
    }

    async fn status(&self) -> Value {
        let url = format!("{}/status", self.base);
        self.send(reqwest::Client::new().get(url)).await
    }

    /// Follow the replacement until ready, and answer every phase it showed.
    async fn follow(&self, what: &str, ready: impl Fn(&Value) -> bool) -> (Vec<String>, Value) {
        let mut phases = Vec::new();
        let mut last = Value::Null;
        let mut poll = interval(Duration::from_millis(100));
        let done = timeout(Duration::from_secs(300), async {
            loop {
                poll.tick().await;
                last = self.status().await;
                let phase = last["phase"].as_str().unwrap_or_default().to_owned();
                if phases.last() != Some(&phase) {
                    phases.push(phase);
                }
                if ready(&last) {
                    return;
                }
            }
        })
        .await;
        assert!(done.is_ok(), "{what}: {phases:?}, last {last}");
        (phases, last)
    }
}

async fn hub(desktop: &Desktop) -> HubState {
    let node = desktop.cp.node().unwrap();
    node.read(|s| s.hub.clone()).await.unwrap()
}

/// The condition holds on every look for longer than two coordinator passes (2 s each).
async fn holds(what: &str, mut check: impl AsyncFnMut() -> bool) {
    let mut poll = interval(Duration::from_millis(100));
    for _ in 0..60 {
        poll.tick().await;
        assert!(check().await, "{what}");
    }
}

fn switchable(desktop: &Desktop, id: &str) -> bool {
    desktop
        .host
        .fleet()
        .and_then(Result::ok)
        .and_then(|fleet| fleet.control_plane)
        .and_then(|cp| cp.switchable_node_ids)
        .is_some_and(|ids| ids.iter().any(|other| other == id))
}

fn online(desktop: &Desktop, id: &str) -> bool {
    let fleet = desktop.host.fleet().unwrap().unwrap();
    fleet.machines.iter().any(|m| {
        m.status.machine.node_id == id && m.status.state == goat2_contracts::MachineState::Online
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_laptop_takes_over_the_hub_and_keeps_it_when_the_old_one_returns() {
    // The old laptop founded the fleet and holds the bots. The new one has no history.
    let old = Desktop::upgrade(A).await;
    let new = Desktop::fresh(B).await;
    for desktop in [&old, &new] {
        let settings = desktop.host.settings_store().get();
        assert!(!settings.hub_standby_replication);
    }
    let window = Window::open(&new).await;
    // Asked for before joining, but the person expects the Hub on another computer than it is on.
    let armed = window
        .arm(json!({"preferMakeHub": true, "replacingNodeId": A,
            "expectedPreviousHubNodeId": "always-on-studio"}))
        .await;
    assert_eq!(armed["active"], true);
    assert_eq!(armed["targetNodeId"], B);
    let (mut first, mut second) = pen::pair(&old, &new).await;

    let (_, blocked) = window
        .follow("joined and refused", |s| {
            s["currentHubNodeId"] == A && s["error"].is_string() && switchable(&new, B)
        })
        .await;
    assert_eq!(blocked["phase"], "enrolling_hub");
    assert_eq!(blocked["canRetirePrevious"], false);
    let joined = hub(&old).await;
    assert_eq!(joined.owner, A);
    assert!(joined.clean.is_none(), "no copy is kept by default");
    holds("an unexpected Hub stays where it is", async || {
        let now = hub(&old).await;
        now.owner == A && now.generation == joined.generation && now.transfer.is_none()
    })
    .await;

    // The same request for the Hub that is really being replaced.
    let armed = window
        .arm(json!({"preferMakeHub": true, "replacingNodeId": A}))
        .await;
    assert_eq!(armed["error"], Value::Null);
    let (phases, done) = window
        .follow("Hub moved to the new laptop", |s| s["phase"] == "completed")
        .await;
    assert!(phases.iter().any(|p| p == "switching_hub"), "{phases:?}");
    assert_eq!(
        done,
        json!({"active": false, "phase": "completed", "targetNodeId": B, "currentHubNodeId": B,
            "replacingNodeId": A, "canRetirePrevious": true, "error": null})
    );
    wait_for(
        "both laptops see the new Hub",
        Duration::from_secs(300),
        || owner(&new.host).is_some_and(|o| o.node_id == B && Some(o) == owner(&old.host)),
    )
    .await;
    let moved = hub(&new).await;
    assert!(moved.pinned && moved.ready());
    assert!(moved.generation > joined.generation);
    let main = |host: &Host| {
        let bots = host.bots_snapshot();
        bots.into_iter()
            .find(|b| b.role == BotRole::Main && b.archived_at.is_none())
            .unwrap()
    };
    new.history(&main(&new.host), "Old plan");
    let settings = old.host.settings_store().get();
    assert!(!settings.hub_standby_replication, "copied on demand only");

    // The old laptop drops off the network, the new one works alone, then the old one returns.
    first.online(false);
    second.online(false);
    wait("the old laptop is offline", || !online(&new, A)).await;
    talk(&new.host, &main(&new.host), "Plan while alone", None).await;
    first.online(true);
    second.online(true);
    wait("the old laptop is back", || {
        online(&new, A) && online(&old, B)
    })
    .await;
    holds("the Hub stays pinned on the new laptop", async || {
        let (here, there) = (hub(&new).await, hub(&old).await);
        [&here, &there].iter().all(|h| {
            h.owner == B && h.pinned && h.generation == moved.generation && h.transfer.is_none()
        })
    })
    .await;
    let after = window.status().await;
    assert_eq!(after["currentHubNodeId"], B);
    assert_eq!(after["canRetirePrevious"], true);
    first.assert_running();
    second.assert_running();
    tokio::join!(old.host.shutdown(), new.host.shutdown());
}
