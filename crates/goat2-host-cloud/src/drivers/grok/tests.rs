//! The driver against a scripted Grok on a paused clock. No test sends a request.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};

use goat2_contracts::ProviderInstanceId;
use goat2_contracts::{CloudAgentRequest, CloudAgentResult, CloudAgentSessionState, CommandError};
use goat2_engine_api::{LaunchSpec, ProviderTarget};
use goat2_host_engines::providers::account_start::AccountRefusal;
use goat2_host_engines::providers::cloud_accounts::CloudAccountRow;
use goat2_host_ports::cloud::{CloudAccounts, CloudCall, CloudRuntimePort};

use super::api::Chunks;
use super::*;
use crate::cloud::CloudRuntimeDispatch;

const SECRET: &str = "crsr_0123456789abcdef0123456789abcdef";

#[derive(Default)]
struct World {
    agent: String,
    /// Runs, oldest first.
    runs: Vec<(String, String)>,
    /// The agent GOAT asked for, once it exists.
    id: Option<String>,
    log: Vec<(String, Option<Value>)>,
    /// What creating an agent answers instead of 200, and whether the agent exists anyway.
    create: Option<(Option<u16>, bool)>,
    environments: Vec<Value>,
    repositories: Vec<&'static str>,
    /// A steer finds no run.
    steer_queues: bool,
    /// Runs that start by themselves after a cancel.
    late_runs: usize,
    cancel_fails: bool,
    /// Answers of streams, each with the status of a refusal or its parts.
    streams: VecDeque<Result<Vec<&'static str>, u16>>,
    stream_from: Vec<Option<String>>,
    /// The list of models cannot be read.
    models_fail: bool,
    /// The list of models is never answered, whatever time limit the request has.
    models_hang: bool,
    /// How long the list of repositories takes.
    repositories_take: Duration,
}

impl World {
    fn run(&mut self, status: &str) {
        let id = format!("run-{}", self.runs.len() + 1);
        self.runs.push((id, status.to_owned()));
        self.agent = "ACTIVE".into();
    }
    fn rest(&mut self, status: &str) {
        self.runs.last_mut().unwrap().1 = status.into();
        self.agent = "IDLE".into();
    }
    fn agent(&self) -> Value {
        json!({ "id": self.id, "status": self.agent, "latestRunId": self.runs.last().map(|run| &run.0) })
    }
}

fn said(status: u16) -> Failure {
    let text = format!("The provider answered {status}: {SECRET}");
    let error = match status {
        401 | 403 => DriverError::AccessRefused(text),
        429 | 503 => DriverError::RateLimited {
            retry_after: Some(Duration::from_secs(5)),
            message: text,
        },
        500.. => DriverError::Unconfirmed(text),
        _ => DriverError::Refused(text),
    };
    Failure {
        status: Some(status),
        error,
    }
}

fn lost() -> Failure {
    Failure {
        status: None,
        error: DriverError::Unconfirmed("The provider did not answer in time.".into()),
    }
}

#[derive(Clone, Default)]
struct Grok(Arc<Mutex<World>>);

struct Parts(VecDeque<&'static str>);

#[async_trait]
impl Chunks for Parts {
    async fn next(&mut self) -> Result<Option<Vec<u8>>, DriverError> {
        match self.0.pop_front() {
            Some(part) => Ok(Some(part.as_bytes().to_vec())),
            // A stream of a working run stays open.
            None => std::future::pending().await,
        }
    }
}

#[async_trait]
impl Api for Grok {
    async fn ask(
        &self,
        _: &DriverCall<'_>,
        path: &str,
        body: Option<Value>,
        _: Duration,
    ) -> Result<Value, Failure> {
        if path == "/repositories" {
            let takes = self.world().repositories_take;
            // discipline-allow: test-fixed-sleep paused test clock, no real wait
            tokio::time::sleep(takes).await;
        }
        if path == "/models" && self.world().models_hang {
            std::future::pending::<()>().await;
        }
        let mut world = self.world();
        world.log.push((path.to_owned(), body.clone()));
        let parts: Vec<&str> = path.trim_start_matches('/').split(['/', '?']).collect();
        match (&parts[..], body) {
            (["agents"], Some(body)) => {
                let (status, exists) = world.create.unwrap_or((Some(200), true));
                if exists {
                    world.id = body["agentId"].as_str().map(str::to_owned);
                    world.run("CREATING");
                }
                match status {
                    Some(200) => Ok(
                        json!({ "agent": world.agent(), "run": { "id": "run-1", "status": "CREATING" } }),
                    ),
                    Some(status) => Err(said(status)),
                    None => Err(lost()),
                }
            }
            (["agents", id], None) if world.id.as_deref() == Some(*id) => Ok(world.agent()),
            (["agents", _], None) => Err(said(404)),
            (["agents", _, "runs", run], None) => {
                let run = world.runs.iter().find(|(id, _)| id == run).unwrap();
                Ok(json!({ "id": run.0, "status": run.1 }))
            }
            (["agents", _, "runs"], Some(body)) if body["delivery"] == "steer" => {
                let delivery = if world.steer_queues {
                    "queued"
                } else {
                    "steered"
                };
                Ok(json!({ "delivery": delivery }))
            }
            (["agents", _, "runs"], Some(_)) => {
                world.run("CREATING");
                Ok(json!({ "run": {} }))
            }
            (["agents", _, "runs", _, "cancel"], Some(_)) if world.cancel_fails => Err(said(409)),
            (["agents", _, "runs", _, "cancel"], Some(_)) => {
                world.rest("CANCELLED");
                if world.late_runs > 0 {
                    world.late_runs -= 1;
                    world.run("RUNNING");
                }
                Ok(json!({}))
            }
            (["environments", filter], None) if filter.contains('=') => {
                Ok(json!({ "items": world.environments }))
            }
            (["environments", id], None) => {
                let found = world.environments.iter().find(|found| found["id"] == *id);
                Ok(found.unwrap().clone())
            }
            (["repositories"], None) => {
                let items: Vec<_> = world
                    .repositories
                    .iter()
                    .map(|url| json!({ "url": url }))
                    .collect();
                Ok(json!({ "items": items }))
            }
            (["models"], None) if world.models_fail => Err(said(500)),
            (["models"], None) => Ok(
                json!({ "items": [{ "id": "composer-2.5", "displayName": "Composer 2.5" },
                { "id": "thinker", "displayName": "Thinker", "aliases": ["think"], "parameters": [
                { "id": "fast", "values": [{ "value": "true" }] },
                { "id": "reasoning_effort", "values": [{ "value": "low" }, { "value": "high" }] }] }] }),
            ),
            other => panic!("unexpected request {other:?}"),
        }
    }

    async fn stream(
        &self,
        _: &DriverCall<'_>,
        _: &str,
        from: Option<&str>,
    ) -> Result<Box<dyn Chunks>, Failure> {
        let mut world = self.world();
        world.stream_from.push(from.map(str::to_owned));
        match world.streams.pop_front() {
            Some(Ok(parts)) => Ok(Box::new(Parts(parts.into()))),
            Some(Err(status)) => Err(said(status)),
            None => Err(said(500)),
        }
    }
}

impl Grok {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
    /// The requests that change something.
    fn posts(&self) -> Vec<String> {
        let log = std::mem::take(&mut self.world().log);
        let posts = log.into_iter().filter(|(_, body)| body.is_some());
        posts
            .map(|(path, body)| {
                let steer = body.unwrap()["delivery"] == "steer";
                let last = path.rsplit('/').next().unwrap().to_owned();
                if steer { format!("{last} steer") } else { last }
            })
            .collect()
    }
}

/// One account with a key.
struct Accounts {
    key: bool,
}

impl CloudAccounts for Accounts {
    fn accounts(&self, _: &CloudAccountRule) -> Vec<CloudAccountRow> {
        vec![CloudAccountRow {
            instance_id: "grok".into(),
            display_name: None,
            health: serde_json::from_value(json!({ "status": "open" })).unwrap(),
            has_credential: true,
        }]
    }
    fn check(&self, _: &CloudAccountRule, _: &str) -> Result<(), AccountRefusal> {
        Ok(())
    }
    fn check_session(&self, _: &CloudAccountRule, _: &str) -> Result<(), AccountRefusal> {
        Ok(())
    }
    fn check_cost(&self, _: &str) -> Result<(), AccountRefusal> {
        Ok(())
    }
    fn select(&self, _: &CloudAccountRule) -> Result<String, AccountRefusal> {
        Ok("grok".into())
    }
    fn target(&self, id: &str) -> Result<ProviderTarget, String> {
        let mut env = std::collections::BTreeMap::new();
        if self.key {
            env.insert(KEY.to_owned(), SECRET.to_owned());
        }
        Ok(ProviderTarget {
            instance_id: ProviderInstanceId::new(id.to_owned()),
            launch: Some(LaunchSpec {
                env,
                ..LaunchSpec::default()
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        })
    }
    fn secret_setting(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    fn stored_secrets(&self) -> Vec<String> {
        vec![SECRET.into()]
    }
}

struct Lab {
    grok: Grok,
    accounts: Accounts,
    runtime: CloudRuntimeDispatch,
    dir: tempfile::TempDir,
}

fn lab(world: World) -> Lab {
    let grok = Grok(Arc::new(Mutex::new(world)));
    let dir = tempfile::tempdir().unwrap();
    let driver = GrokCloud {
        api: Arc::new(grok.clone()),
        program: Program::default(),
    };
    Lab {
        runtime: CloudRuntimeDispatch::with_drivers(dir.path().into(), vec![Arc::new(driver)]),
        grok,
        accounts: Accounts { key: true },
        dir,
    }
}

impl Lab {
    async fn run(&self, request: Value) -> Result<CloudAgentResult, CommandError> {
        let call = CloudCall {
            accounts: &self.accounts,
            holder: None,
        };
        let request: CloudAgentRequest = serde_json::from_value(request).unwrap();
        self.runtime.run(call, &request).await
    }
    async fn session(&self, request: Value) -> Result<CloudAgentSessionState, CommandError> {
        match self.run(request).await? {
            CloudAgentResult::Session { session, .. } => Ok(*session),
            other => panic!("not a session: {other:?}"),
        }
    }
    async fn spawn(&self, more: Value) -> Result<CloudAgentSessionState, CommandError> {
        let mut input = json!({ "providerId": "grokCloud", "prompt": "Fix it" });
        for (name, value) in more.as_object().unwrap() {
            input[name] = value.clone();
        }
        self.session(json!({ "kind": "spawn", "input": input }))
            .await
    }
    async fn control(
        &self,
        id: &str,
        control: Value,
    ) -> Result<CloudAgentSessionState, CommandError> {
        self.session(json!({ "kind": "control", "id": id, "control": control }))
            .await
    }
    async fn read(&self, id: &str) -> Result<CloudAgentSessionState, CommandError> {
        self.session(json!({ "kind": "session", "id": id, "refresh": true }))
            .await
    }
    async fn rows(&self) -> Vec<CloudAgentSessionState> {
        match self.run(json!({ "kind": "sessions" })).await.unwrap() {
            CloudAgentResult::Sessions { sessions, .. } => sessions,
            other => panic!("not a list: {other:?}"),
        }
    }
    async fn started(&self) -> String {
        let id = self.spawn(json!({})).await.unwrap().id;
        self.grok.posts();
        id
    }
    /// The body of the request that created the agent.
    fn created(&self) -> Value {
        let world = self.grok.world();
        let sent = world.log.iter().rev().find(|(path, _)| path == "/agents");
        sent.unwrap().1.clone().unwrap()
    }
}

fn app(branch: Option<&str>) -> Value {
    let mut repo = json!({ "remoteUrl": "https://github.com/acme/app" });
    if let Some(branch) = branch {
        repo["branch"] = json!(branch);
    }
    json!([repo])
}

fn environment(name: &str, platform: Option<&str>, repos: &[&str]) -> Value {
    let repos: Vec<_> = repos.iter().map(|url| json!({ "url": url })).collect();
    let configuration = json!({ "platform": platform }).to_string();
    json!({ "id": name, "name": name, "repos": repos, "environmentJson": configuration })
}

#[tokio::test(start_paused = true)]
async fn a_start_names_the_agent_and_its_page() {
    let lab = lab(World::default());
    let started = lab
        .spawn(json!({ "repos": app(Some("next")), "model": "think", "effort": "high", "title": "Fix" }))
        .await
        .unwrap();
    let id = started.session_id.unwrap();
    assert_eq!(started.url, Some(format!("https://cursor.com/agents/{id}")));
    assert_eq!(started.lifecycle, Lifecycle::Booting);
    let expected = json!({ "agentId": id, "prompt": { "text": "Fix it" }, "name": "Fix",
        "model": { "id": "think", "params": [{ "id": "reasoning_effort", "value": "high" }] },
        "repos": [{ "url": "https://github.com/acme/app", "startingRef": "next" }] });
    assert_eq!(lab.created(), expected);
    let refused = lab
        .spawn(json!({ "model": "think", "effort": "max" }))
        .await
        .unwrap_err();
    assert!(refused.message.contains("low, high"));
    let refused = lab.spawn(json!({ "maxCostCents": 500 })).await.unwrap_err();
    assert_eq!(refused.reason, "not_supported");
}

#[tokio::test(start_paused = true)]
async fn a_start_whose_answer_is_lost_is_settled_by_its_id_or_stays_unknown() {
    // The agent exists, whatever the answer was.
    for status in [None, Some(409), Some(500), Some(503)] {
        let lab = lab(World {
            create: Some((status, true)),
            ..World::default()
        });
        let started = lab.spawn(json!({})).await.unwrap();
        assert_eq!(started.lifecycle, Lifecycle::Booting, "{status:?}");
    }
    for status in [None, Some(500), Some(503)] {
        let lab = lab(World {
            create: Some((status, false)),
            ..World::default()
        });
        assert_eq!(
            lab.spawn(json!({})).await.unwrap_err().reason,
            "unknown_outcome"
        );
        let row = lab.rows().await.remove(0);
        assert_eq!(row.lifecycle, Lifecycle::Unconfirmed, "{status:?}");
        assert!(row.session_id.unwrap().starts_with("bc-"));
    }
    for (status, reason) in [
        (400, "provider_refused"),
        (403, "access_refused"),
        (429, "rate_limited"),
    ] {
        let lab = lab(World {
            create: Some((Some(status), false)),
            ..World::default()
        });
        let refused = lab.spawn(json!({})).await.unwrap_err();
        assert_eq!(refused.reason, reason);
        assert!(!refused.message.contains(SECRET));
        assert!(lab.rows().await.is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_operating_system_is_a_saved_environment_of_the_same_repositories() {
    let url = "https://github.com/acme/app";
    let lab = lab(World {
        environments: vec![
            environment(
                "both",
                Some("macos"),
                &[url, "https://github.com/acme/other"],
            ),
            environment("mac", Some("macos"), &["github.com/Acme/App"]),
            environment("plain", None, &[url]),
            json!({ "id": "file", "name": "file", "repos": [{ "url": url }], "repoFile": { "path": "x" } }),
        ],
        ..World::default()
    });
    lab.spawn(json!({ "repos": app(None), "operatingSystem": "macos" }))
        .await
        .unwrap();
    let created = lab.created();
    assert_eq!(created["env"], json!({ "type": "cloud", "name": "mac" }));
    assert_eq!(created.get("repos"), None);
    lab.spawn(json!({ "repos": app(None), "operatingSystem": "linux" }))
        .await
        .unwrap();
    assert_eq!(lab.created()["env"]["name"], "plain");
    lab.spawn(json!({ "repos": app(None), "vmPreset": "mac", "operatingSystem": "macos" }))
        .await
        .unwrap();
    assert_eq!(lab.created()["env"]["name"], "mac");
    lab.grok.posts();
    for (more, says) in [
        (
            json!({ "repos": app(None), "operatingSystem": "windows" }),
            "no saved environment",
        ),
        (
            json!({ "repos": app(None), "vmPreset": "both" }),
            "other repositories",
        ),
        (
            json!({ "repos": app(None), "vmPreset": "gone" }),
            "no environment named gone",
        ),
        (
            json!({ "repos": app(None), "vmPreset": "mac", "operatingSystem": "linux" }),
            "not known to run",
        ),
        (
            json!({ "repos": app(None), "vmPreset": "file", "operatingSystem": "linux" }),
            "not known to run",
        ),
        (
            json!({ "repos": app(Some("next")), "vmPreset": "mac" }),
            "without a branch",
        ),
    ] {
        let refused = lab.spawn(more.clone()).await.unwrap_err();
        assert!(
            refused.message.contains(says),
            "{more}: {}",
            refused.message
        );
    }
    assert!(lab.grok.posts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_message_starts_a_run_only_when_a_person_says_so() {
    let lab = lab(World::default());
    let id = lab.started().await;
    let quiet = json!({ "kind": "send", "text": "hi" });
    let waking = json!({ "kind": "send", "text": "hi", "allowWake": true });
    lab.control(&id, quiet.clone()).await.unwrap();
    assert_eq!(lab.grok.posts(), ["runs steer"]);
    // The stored state still says that it works.
    lab.grok.world().rest("FINISHED");
    assert_eq!(
        lab.control(&id, quiet.clone()).await.unwrap_err().reason,
        "would_wake"
    );
    assert!(lab.grok.posts().is_empty());
    assert_eq!(
        lab.control(&id, waking).await.unwrap().lifecycle,
        Lifecycle::Running
    );
    assert_eq!(lab.grok.posts(), ["runs"]);
    // The run ends between the look and the steer.
    lab.grok.world().steer_queues = true;
    let queued = lab.control(&id, quiet).await.unwrap_err();
    assert_eq!(queued.reason, "unknown_outcome");
    assert!(queued.message.contains("starts its next run"));
}

#[tokio::test(start_paused = true)]
async fn a_stop_is_done_when_the_agent_rests() {
    let lab = lab(World {
        late_runs: 1,
        ..World::default()
    });
    let id = lab.started().await;
    let stop = json!({ "kind": "stop" });
    let stopped = lab.control(&id, stop.clone()).await.unwrap();
    assert_eq!(stopped.lifecycle, Lifecycle::Sleeping);
    assert_eq!(lab.grok.posts(), ["cancel", "cancel"]);
    lab.control(&id, stop.clone()).await.unwrap();
    assert!(lab.grok.posts().is_empty());
    lab.grok.world().run("RUNNING");
    lab.grok.world().cancel_fails = true;
    let lost = lab.control(&id, stop).await.unwrap_err();
    assert_eq!(lost.reason, "unknown_outcome");
}

#[tokio::test(start_paused = true)]
async fn a_working_run_is_followed_from_where_the_last_look_ended() {
    let lab = lab(World::default());
    let id = lab.started().await;
    let first = vec![
        "id: 1\nevent: assistant\ndata: {\"text\":\"Reading. Authorization: Bearer \"}\n\n",
        "id: 2\nevent: assistant\ndata: {\"text\":\"abcdefghijklmnopqrstuvwxyz0123456789\"}\n\n",
        "id: 3\nevent: tool_call\ndata: {}\n\nid: 4\nevent: assistant\ndata: {\"text\":\"Bearer \"}\n\n",
    ];
    lab.grok.world().streams.extend([
        Ok(first),
        Ok(vec![]),
        Err(410),
        Ok(vec!["id: 9\nevent: assistant\ndata: {\"text\":\"Later\"}\n\nid: 10\nevent: tool_call\ndata: {}\n\n"]),
    ]);
    let read = lab.read(&id).await.unwrap();
    let message = read.message.unwrap();
    assert!(message.starts_with("Reading."), "{message}");
    assert!(!message.contains("abcdefghijklmnopqrstuvwxyz"), "{message}");
    // Nothing new was said, so the message stays.
    assert_eq!(lab.read(&id).await.unwrap().message, Some(message));
    assert_eq!(
        lab.read(&id).await.unwrap().message.as_deref(),
        Some("Later")
    );
    let from = |id: &str| Some(id.to_owned());
    assert_eq!(
        lab.grok.world().stream_from,
        [None, from("3"), from("3"), None]
    );
    let file = std::fs::read_to_string(lab.dir.path().join("cloud/sessions.json")).unwrap();
    assert!(file.contains("run-1 10"));
    assert!(!file.contains("abcdefghijklmnopqrstuvwxyz"));
    // A run that is over is not followed, and a read changes nothing at Grok.
    lab.grok.world().rest("FINISHED");
    assert_eq!(lab.read(&id).await.unwrap().lifecycle, Lifecycle::Sleeping);
    assert_eq!(lab.grok.world().stream_from.len(), 4);
    assert!(lab.grok.posts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_private_key_that_is_said_over_two_looks_is_never_stored() {
    const HEAD: &str = concat!(
        "id: 1\nevent: assistant\ndata: {\"text\":\"Found -----BEGIN ",
        "PRIVATE KEY-----\\nMC4CAQAwBQYDK2VwBCIE\"}\n\n"
    );
    const TAIL: &str = concat!(
        "id: 2\nevent: assistant\ndata: {\"text\":\"IGZha2VmYWtlZmFrZQ==\\n-----END ",
        "PRIVATE KEY----- there\"}\n\nid: 3\nevent: tool_call\ndata: {}\n\n"
    );
    let lab = lab(World::default());
    let id = lab.started().await;
    lab.grok
        .world()
        .streams
        .extend([Ok(vec![HEAD]), Ok(vec![HEAD, TAIL])]);
    assert_eq!(lab.read(&id).await.unwrap().message, None);
    let message = lab.read(&id).await.unwrap().message.unwrap();
    assert!(message.starts_with("Found"), "{message}");
    let file = std::fs::read_to_string(lab.dir.path().join("cloud/sessions.json")).unwrap();
    for part in ["MC4CAQAwBQYDK2VwBCIE", "IGZha2VmYWtlZmFrZQ"] {
        assert!(!message.contains(part) && !file.contains(part), "{message}");
    }
    // The second look began again, because no whole message had ended.
    assert_eq!(lab.grok.world().stream_from, [None, None]);
}

#[tokio::test(start_paused = true)]
async fn an_empty_list_of_repositories_says_nothing() {
    let ask = json!({ "kind": "preflight", "input": { "providerId": "grokCloud", "repos": [
        { "remoteUrl": "https://github.com/Acme/App" }, { "remoteUrl": "https://github.com/acme/other" }] } });
    let access = |answer| match answer {
        CloudAgentResult::Preflight { preflight } => (preflight.repo_results.iter())
            .map(|result| result.access.as_str().to_owned())
            .collect::<Vec<_>>(),
        other => panic!("not a preflight: {other:?}"),
    };
    let empty = lab(World::default());
    let unknown = "unknown_unverified";
    assert_eq!(
        access(empty.run(ask.clone()).await.unwrap()),
        [unknown, unknown]
    );
    let lab = lab(World {
        repositories: vec!["https://github.com/acme/app"],
        ..World::default()
    });
    assert_eq!(
        access(lab.run(ask).await.unwrap()),
        ["accessible", "reauth_or_install_needed"]
    );
}

#[tokio::test(start_paused = true)]
async fn an_account_without_a_key_or_a_sign_in_sends_nothing() {
    let mut lab = lab(World::default());
    lab.accounts.key = false;
    let refused = lab.spawn(json!({})).await.unwrap_err();
    assert_eq!(refused.reason, "credential_missing");
    assert!(refused.message.contains(KEY) && refused.message.contains("Sign it in"));
    assert!(lab.grok.world().log.is_empty());
}

impl Lab {
    /// The models the account offers itself, with the effort levels of each. None: the ones of the provider's entry.
    async fn own_models(&self) -> Option<Vec<(String, Option<String>, Vec<String>)>> {
        let answer = self.run(json!({ "kind": "overview" })).await.unwrap();
        let CloudAgentResult::Overview { mut providers } = answer else {
            panic!("not an overview: {answer:?}")
        };
        let own = providers.remove(0).accounts.remove(0).capabilities?;
        let shown = own.models.into_iter().map(|m| (m.id, m.label, m.efforts));
        Some(shown.collect())
    }
    async fn check(&self) -> CloudAgentResult {
        let ask = json!({ "kind": "preflight", "input": { "providerId": "grokCloud", "repos": app(None) } });
        self.run(ask).await.unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn an_account_with_a_key_offers_the_models_and_efforts_the_api_named() {
    let lab = lab(World::default());
    assert_eq!(lab.own_models().await, None);
    assert!(
        lab.grok.world().log.is_empty(),
        "an overview asks no provider"
    );
    lab.check().await;
    let own = lab.own_models().await.unwrap();
    let named = |id: &str, label: &str, efforts: &[&str]| {
        let efforts = efforts.iter().map(|effort| (*effort).to_owned()).collect();
        (id.to_owned(), Some(label.to_owned()), efforts)
    };
    let expected = [
        named("composer-2.5", "Composer 2.5", &[]),
        named("thinker", "Thinker", &["low", "high"]),
    ];
    assert_eq!(own, expected);
    // Every offered pair is one a start takes.
    let (model, effort) = (&own[1].0, &own[1].2[1]);
    lab.spawn(json!({ "model": model, "effort": effort }))
        .await
        .unwrap();
    let params = json!([{ "id": "reasoning_effort", "value": "high" }]);
    assert_eq!(
        lab.created()["model"],
        json!({ "id": "thinker", "params": params })
    );
}

#[tokio::test(start_paused = true)]
async fn a_list_of_models_that_fails_leaves_the_repository_check_alone() {
    for models_hang in [false, true] {
        let lab = lab(World {
            models_fail: !models_hang,
            models_hang,
            repositories: vec!["https://github.com/acme/app"],
            ..World::default()
        });
        let began = tokio::time::Instant::now();
        let CloudAgentResult::Preflight { preflight } = lab.check().await else {
            panic!("not a preflight")
        };
        let took = began.elapsed();
        let access = &preflight.repo_results[0].access;
        assert_eq!(*access, goat2_contracts::CloudAgentRepoAccess::Accessible);
        assert!(took <= Duration::from_secs(1), "{took:?}");
        assert_eq!(lab.own_models().await, None);
    }
}

/// The request ends 20 seconds after it began. What the provider said just before that still counts.
#[tokio::test(start_paused = true)]
async fn repositories_that_come_late_are_not_lost_to_the_list_of_models() {
    let lab = lab(World {
        models_hang: true,
        repositories_take: Duration::from_millis(19_900),
        repositories: vec!["https://github.com/acme/app"],
        ..World::default()
    });
    let CloudAgentResult::Preflight { preflight } = lab.check().await else {
        panic!("not a preflight")
    };
    let access = &preflight.repo_results[0].access;
    assert_eq!(*access, goat2_contracts::CloudAgentRepoAccess::Accessible);
}
