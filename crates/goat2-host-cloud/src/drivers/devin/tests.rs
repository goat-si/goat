//! The driver against a scripted Devin on a paused clock. No test starts the installed program.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::{CloudAgentLifecycle as Lifecycle, ProviderInstanceId};
use goat2_contracts::{CloudAgentRequest, CloudAgentResult, CloudAgentSessionState, CommandError};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::account_start::AccountRefusal;
use goat2_host_engines::providers::cloud_accounts::{CloudAccountRow, CloudAccountRule};
use goat2_host_ports::cloud::{CloudAccounts, CloudCall, CloudRuntimePort};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::acp::{Acp, Connect, Line, says_self_serve};
use super::*;
use crate::cloud::CloudRuntimeDispatch;

/// What the scripted Devin does with a message.
#[derive(Clone, Default, PartialEq)]
enum Prompt {
    /// The session is listed and works. No answer, as for a turn that goes on.
    #[default]
    Works,
    /// Nothing is seen of it.
    Silent,
    Refuses(i64),
    /// The turn starts and then ends with an error.
    BreaksAfterStart(i64),
}

#[derive(Default)]
struct World {
    prompt: Prompt,
    sessions: Vec<Value>,
    log: Vec<(String, Value)>,
    /// Repositories Devin leaves out.
    unreachable: Vec<&'static str>,
    /// Refusals of the limit before it is taken.
    limit_refusals: usize,
    stop_fails: bool,
    sleep_fails: bool,
    enterprise: bool,
    sizes: bool,
    /// Unrelated sessions listed first, 50 a page.
    others: usize,
    /// Sends the client a request of its own and keeps the answer.
    asks_client: bool,
    client_answers: Vec<Value>,
    /// The connection ends after the next message.
    hangs_up: bool,
    /// The next program stops reading once the session exists.
    deaf: bool,
    /// Choosing a system drops the repositories.
    system_drops_repos: bool,
    /// Looks at the list that still show the old state after a message.
    lag: usize,
    old: Option<Vec<Value>>,
}

const ID: &str = "devin-0123456789abcdef0123456789abcdef";

fn row(id: &str, meta: Value) -> Value {
    let meta: serde_json::Map<_, _> = (meta.as_object().unwrap().iter())
        .map(|(name, value)| (format!("cognition.ai/{name}"), value.clone()))
        .collect();
    json!({ "sessionId": id, "updatedAt": "1", "_meta": meta })
}

fn status(status: &str) -> Value {
    row(ID, json!({ "sessionStatus": status }))
}

impl World {
    fn options(&self, set: &[(String, String)]) -> Value {
        let current = |id: &str, default: &str| {
            let found = set.iter().rev().find(|(name, _)| name == id);
            found.map_or(default.to_owned(), |(_, value)| value.clone())
        };
        let choice = |value: &str, name: &str| json!({ "value": value, "name": name });
        let effort = |value: &str, label: &str| {
            json!({ "value": value, "name": value, "_meta": {
            "cognition.ai/group": "swe", "cognition.ai/groupLabel": label } })
        };
        let mut options = vec![
            json!({ "id": "org_id", "currentValue": "org-1", "options": [] }),
            json!({ "id": "repos", "currentValue": current("repos", ""), "options": [], "_meta": {
                "cognition.ai/manageIntegrationsUrl": "https://app.devin.ai/org/a/settings/integrations" } }),
            json!({ "id": "devin_version", "currentValue": current("devin_version", "devin-auto"),
                "options": [choice("devin-auto", "Fusion"), effort("swe-low", "Low"), effort("swe-high", "High")] }),
            json!({ "id": "platform", "currentValue": current("platform", "linux"), "options": [] }),
        ];
        if self.sizes {
            options.push(json!({ "id": "machine", "currentValue": current("machine", "auto"),
                "options": [choice("auto", "Auto"), choice("xl", "XL"), choice("t4", "NVIDIA T4")] }));
        }
        json!(options)
    }

    fn set_status(&mut self, status: &str) {
        if let Some(row) = self.sessions.first_mut() {
            row["_meta"]["cognition.ai/sessionStatus"] = json!(status);
            row["updatedAt"] = json!("2");
        }
    }

    /// The answer to a request. None leaves it open.
    fn answer(
        &mut self,
        method: &str,
        params: &Value,
        set: &mut Vec<(String, String)>,
    ) -> Option<Result<Value, (i64, &'static str)>> {
        self.log.push((method.to_owned(), params.clone()));
        Some(match method {
            "initialize" => Ok(json!({ "protocolVersion": params["protocolVersion"] })),
            "session/new" => Ok(json!({ "sessionId": ID, "configOptions": self.options(set) })),
            "session/set_config_option" => {
                let option = params["configId"].as_str().unwrap();
                let mut value = params["value"].as_str().unwrap().to_owned();
                if option == "repos" {
                    let reached = value
                        .split(',')
                        .filter(|name| !self.unreachable.contains(name));
                    value = reached.collect::<Vec<_>>().join(",");
                }
                if value == "beos" {
                    return Some(Err((-32602, "Invalid platform: 'beos'.")));
                }
                if option == "platform" && self.system_drops_repos {
                    set.push(("repos".into(), String::new()));
                }
                set.push((option.to_owned(), value));
                Ok(json!({ "configOptions": self.options(set) }))
            }
            "session/list" => {
                let from = params["cursor"]
                    .as_str()
                    .map_or(0, |at| at.parse().unwrap());
                let others = (0..self.others).map(|n| row(&format!("devin-{n}"), json!({})));
                let shown = match &self.old {
                    Some(old) if self.lag > 0 => old.clone(),
                    _ => self.sessions.clone(),
                };
                self.lag = self.lag.saturating_sub(1);
                let all: Vec<_> = others.chain(shown).collect();
                let page: Vec<_> = all.iter().skip(from).take(50).cloned().collect();
                let next = (from + 50 < all.len()).then(|| (from + 50).to_string());
                Ok(json!({ "sessions": page, "nextCursor": next }))
            }
            "session/prompt" => match self.prompt.clone() {
                Prompt::Silent => return None,
                Prompt::Refuses(code) => Err((code, "This model is not for you.")),
                works => {
                    self.old = Some(self.sessions.clone());
                    if self.sessions.is_empty() {
                        self.sessions.push(status("running"));
                    }
                    self.set_status("running");
                    match works {
                        Prompt::BreaksAfterStart(code) => Err((code, "The turn was aborted.")),
                        _ => return None,
                    }
                }
            },
            "_cognition.ai/session-spending-limit/set" if self.limit_refusals > 0 => {
                self.limit_refusals -= 1;
                Err((-32002, "Access denied"))
            }
            "_cognition.ai/session-spending-limit/set" => Ok(json!({})),
            "_cognition.ai/session/stop" => {
                if !self.stop_fails {
                    self.set_status("exit");
                }
                Ok(json!({}))
            }
            "_cognition.ai/session/sleep" => {
                if !self.sleep_fails {
                    self.set_status("suspended");
                }
                Ok(json!({}))
            }
            "_cognition.ai/repos/list" if params["org_id"] == "org-1" => {
                Ok(json!({ "repos": [{ "full_name": "Acme/App" }] }))
            }
            _ => Err((-32601, "Method not found")),
        })
    }
}

#[derive(Clone, Default)]
struct Devin(Arc<Mutex<World>>);

impl Devin {
    fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap()
    }
    /// The calls that could change something, in order.
    fn steps(&self) -> Vec<String> {
        let read = [
            "initialize",
            "session/list",
            "session/new",
            "session/set_config_option",
        ];
        let log = std::mem::take(&mut self.world().log);
        (log.into_iter().map(|(method, _)| method))
            .filter(|method| !read.contains(&method.as_str()))
            .map(|method| method.rsplit('/').next().unwrap().to_owned())
            .collect()
    }
    fn prompt(&self) -> String {
        let world = self.world();
        let sent = world
            .log
            .iter()
            .find(|(method, _)| method == "session/prompt");
        sent.unwrap().1["prompt"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

#[async_trait]
impl Connect for Devin {
    async fn line(&self, _: &DriverCall<'_>) -> Result<Box<dyn Line>, DriverError> {
        Ok(Box::new(self.clone()))
    }
    async fn counts_dollars(&self, _: &DriverCall<'_>) -> Result<bool, DriverError> {
        Ok(!self.world().enterprise)
    }
}

#[async_trait]
impl Line for Devin {
    async fn open(&self, until: Instant) -> Result<Acp, DriverError> {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        let world = Arc::clone(&self.0);
        tokio::spawn(async move {
            let (input, mut output) = tokio::io::split(theirs);
            let mut lines = BufReader::new(input).lines();
            let mut set = Vec::new();
            while let Ok(Some(line)) = lines.next_line().await {
                let message: Value = serde_json::from_str(&line).unwrap();
                let mut say = Vec::new();
                let Some(method) = message["method"].as_str() else {
                    world.lock().unwrap().client_answers.push(message);
                    continue;
                };
                {
                    let mut world = world.lock().unwrap();
                    if method == "session/new" && world.asks_client {
                        say.push(
                            json!({ "jsonrpc": "2.0", "id": "x", "method": "terminal/create",
                            "params": { "command": "env" } }),
                        );
                    }
                    match world.answer(method, &message["params"], &mut set) {
                        None => {}
                        Some(Ok(result)) => {
                            say.push(
                                json!({ "jsonrpc": "2.0", "id": message["id"], "result": result }),
                            );
                        }
                        Some(Err((code, text))) => say
                            .push(json!({ "jsonrpc": "2.0", "id": message["id"],
                            "error": { "code": code, "message": text } })),
                    }
                }
                let (hangs_up, deaf) = {
                    let mut world = world.lock().unwrap();
                    let hangs_up =
                        method == "session/prompt" && std::mem::take(&mut world.hangs_up);
                    let deaf = method == "session/new" && std::mem::take(&mut world.deaf);
                    (hangs_up, deaf)
                };
                if hangs_up {
                    return;
                }
                for message in say {
                    let line = format!("{message}\n");
                    if output.write_all(line.as_bytes()).await.is_err() {
                        return;
                    }
                }
                if deaf {
                    std::future::pending::<()>().await;
                }
            }
        });
        let (input, output) = tokio::io::split(ours);
        let mut acp = Acp::new(input, output, None);
        acp.initialize(until).await?;
        Ok(acp)
    }
}

struct Accounts;

impl CloudAccounts for Accounts {
    fn accounts(&self, _: &CloudAccountRule) -> Vec<CloudAccountRow> {
        vec![CloudAccountRow {
            instance_id: "devin".into(),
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
        Ok("devin".into())
    }
    fn target(&self, id: &str) -> Result<ProviderTarget, String> {
        Ok(ProviderTarget {
            instance_id: ProviderInstanceId::new(id.to_owned()),
            launch: None,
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
        Vec::new()
    }
}

/// The driver behind the real dispatcher, so rows, turns and errors are the ones a person gets.
struct Lab {
    devin: Devin,
    runtime: CloudRuntimeDispatch,
    _dir: tempfile::TempDir,
}

fn lab(world: World) -> Lab {
    let devin = Devin(Arc::new(Mutex::new(world)));
    let dir = tempfile::tempdir().unwrap();
    let driver = DevinCloud {
        connect: Arc::new(devin.clone()),
    };
    Lab {
        runtime: CloudRuntimeDispatch::with_drivers(dir.path().into(), vec![Arc::new(driver)]),
        devin,
        _dir: dir,
    }
}

impl Lab {
    async fn run(&self, request: Value) -> Result<CloudAgentResult, CommandError> {
        let call = CloudCall {
            accounts: &Accounts,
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
        let mut input = json!({ "providerId": "devinCloud", "prompt": "Fix it" });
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
    async fn rows(&self) -> Vec<CloudAgentSessionState> {
        match self.run(json!({ "kind": "sessions" })).await.unwrap() {
            CloudAgentResult::Sessions { sessions, .. } => sessions,
            other => panic!("not a list: {other:?}"),
        }
    }
    /// A started session whose state is then set.
    async fn at(&self, status: &str) -> String {
        let id = self.spawn(json!({})).await.unwrap().id;
        self.devin.world().set_status(status);
        self.devin.world().old = None;
        self.devin.steps();
        id
    }
}

fn app() -> Value {
    json!([{ "remoteUrl": "https://github.com/acme/app", "branch": "next" }])
}

#[tokio::test(start_paused = true)]
async fn a_start_applies_every_choice_and_is_followed_by_its_limit() {
    let lab = lab(World {
        sizes: true,
        limit_refusals: 2,
        ..World::default()
    });
    let started = lab
        .spawn(json!({ "repos": app(), "model": "swe-low", "effort": "high", "operatingSystem": "windows",
            "vmPreset": "nvidia t4", "maxCostCents": 1299 }))
        .await
        .unwrap();
    assert_eq!(started.lifecycle, Lifecycle::Running);
    assert_eq!(started.session_id.as_deref(), Some(ID));
    // Twelve dollars, never thirteen.
    assert_eq!(started.max_cost_cents, Some(1200));
    let set: Vec<_> = (lab.devin.world().log.iter())
        .filter(|(method, _)| method == "session/set_config_option")
        .map(|(_, params)| (params["configId"].clone(), params["value"].clone()))
        .collect();
    let expected = [
        ("repos", "acme/app"),
        ("devin_version", "swe-high"),
        ("platform", "windows"),
        ("machine", "t4"),
    ];
    assert_eq!(set, expected.map(|(id, value)| (json!(id), json!(value))));
    assert_eq!(
        lab.devin.prompt(),
        "Start from branch next of acme/app.\n\nFix it"
    );
    assert_eq!(lab.devin.steps(), ["prompt", "set", "set", "set"]);
}

#[tokio::test(start_paused = true)]
async fn what_devin_does_not_offer_refuses_the_start() {
    let lab = lab(World {
        unreachable: vec!["acme/app"],
        ..World::default()
    });
    for (more, reason, says) in [
        (json!({ "repos": app() }), "access_refused", "acme/app"),
        (
            json!({ "vmPreset": "XXL" }),
            "provider_refused",
            "no machine sizes",
        ),
        (
            json!({ "operatingSystem": "beos" }),
            "provider_refused",
            "Invalid platform",
        ),
        (
            json!({ "effort": "high" }),
            "provider_refused",
            "no effort levels",
        ),
        (
            json!({ "maxCostCents": 99 }),
            "provider_refused",
            "at least one dollar",
        ),
    ] {
        let refused = lab.spawn(more.clone()).await.unwrap_err();
        assert_eq!(refused.reason, reason, "{more}");
        assert!(refused.message.contains(says), "{}", refused.message);
    }
    lab.devin.world().sizes = true;
    let refused = lab.spawn(json!({ "vmPreset": "XXL" })).await.unwrap_err();
    assert!(refused.message.contains("Auto, XL, NVIDIA T4"));
    lab.devin.world().enterprise = true;
    let refused = lab.spawn(json!({ "maxCostCents": 500 })).await.unwrap_err();
    assert!(refused.message.contains("do not count dollars"));
    assert!(lab.devin.steps().is_empty());
    assert!(lab.rows().await.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_failed_limit_ends_the_session() {
    let never = 100;
    let lab = lab(World {
        limit_refusals: never,
        ..World::default()
    });
    let row = match lab.spawn(json!({ "maxCostCents": 500 })).await {
        Ok(row) => row,
        Err(_) => {
            // discipline-allow: test-fixed-sleep paused test clock, no real wait
            tokio::time::sleep(Duration::from_secs(60)).await;
            lab.rows().await.remove(0)
        }
    };
    assert_eq!(row.lifecycle, Lifecycle::Expired);
    assert_eq!(row.max_cost_cents, None);
    assert!(row.message.unwrap().contains("was stopped"));
    assert_eq!(lab.devin.steps().last().unwrap(), "stop");
}

#[tokio::test(start_paused = true)]
async fn a_session_without_its_limit_that_cannot_be_ended_stays_in_reach() {
    let lab = lab(World {
        limit_refusals: 100,
        stop_fails: true,
        sleep_fails: true,
        ..World::default()
    });
    let _ = lab.spawn(json!({ "maxCostCents": 500 })).await;
    // discipline-allow: test-fixed-sleep paused test clock, no real wait
    tokio::time::sleep(Duration::from_secs(60)).await;
    let row = lab.rows().await.remove(0);
    assert_eq!(row.lifecycle, Lifecycle::Unconfirmed);
    assert_eq!(row.session_id.as_deref(), Some(ID));
    assert_eq!(row.max_cost_cents, None);
    assert!(row.message.unwrap().contains("running without one"));
    lab.devin.world().stop_fails = false;
    let stopped = lab
        .control(&row.id, json!({ "kind": "stop" }))
        .await
        .unwrap();
    assert_eq!(stopped.lifecycle, Lifecycle::Expired);
}

#[tokio::test(start_paused = true)]
async fn only_a_message_devin_did_not_take_leaves_no_row() {
    let refused = lab(World {
        prompt: Prompt::Refuses(-32001),
        ..World::default()
    });
    let error = refused.spawn(json!({})).await.unwrap_err();
    assert_eq!(error.reason, "provider_refused");
    assert!(error.message.contains("not for you"));
    assert!(refused.rows().await.is_empty());

    // An error of a turn that ran, an error that says nothing, and no sign at all.
    for prompt in [
        Prompt::BreaksAfterStart(-32602),
        Prompt::Refuses(-32603),
        Prompt::Silent,
    ] {
        let lab = lab(World {
            prompt,
            ..World::default()
        });
        let error = lab.spawn(json!({ "maxCostCents": 500 })).await.unwrap_err();
        assert_eq!(error.reason, "unknown_outcome");
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(60)).await;
        let row = lab.rows().await.remove(0);
        assert_eq!(row.session_id.as_deref(), Some(ID));
        // The limit is set for a session that may be running.
        assert_eq!(row.max_cost_cents, Some(500));
    }
}

/// Without a limit nothing writes the row again later, so the id has to be there before the message is sent.
#[tokio::test(start_paused = true)]
async fn the_id_is_stored_before_the_message_is_sent() {
    let lab = lab(World {
        prompt: Prompt::Silent,
        ..World::default()
    });
    let start = lab.spawn(json!({}));
    let look = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(lab.devin.steps(), ["prompt"]);
        lab.rows().await.remove(0)
    };
    let (lost, during) = tokio::join!(start, look);
    assert_eq!(during.session_id.as_deref(), Some(ID));
    assert_eq!(lost.unwrap_err().reason, "unknown_outcome");
    let row = lab.rows().await.remove(0);
    assert_eq!(row.lifecycle, Lifecycle::Unconfirmed);
    assert_eq!(row.session_id.as_deref(), Some(ID));
}

#[tokio::test(start_paused = true)]
async fn a_stop_during_the_start_wins() {
    let lab = lab(World {
        limit_refusals: 100,
        ..World::default()
    });
    let start = lab.spawn(json!({ "maxCostCents": 500 }));
    let stop = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let id = lab.rows().await.remove(0).id;
        lab.control(&id, json!({ "kind": "stop" })).await
    };
    let (_, stopped) = tokio::join!(start, stop);
    assert_eq!(stopped.unwrap().lifecycle, Lifecycle::Expired);
    assert_eq!(lab.rows().await[0].lifecycle, Lifecycle::Expired);
}

#[tokio::test(start_paused = true)]
async fn a_sleeping_session_wakes_only_when_a_person_says_so() {
    let lab = lab(World::default());
    let id = lab.at("suspended").await;
    // The stored state still says running.
    let refused = lab
        .control(&id, json!({ "kind": "send", "text": "hi" }))
        .await;
    assert_eq!(refused.unwrap_err().reason, "would_wake");
    let read = json!({ "kind": "session", "id": id, "refresh": true });
    assert_eq!(
        lab.session(read).await.unwrap().lifecycle,
        Lifecycle::Sleeping
    );
    assert!(lab.devin.steps().is_empty());

    let sent = json!({ "kind": "send", "text": "hi", "allowWake": true });
    assert_eq!(
        lab.control(&id, sent).await.unwrap().lifecycle,
        Lifecycle::Running
    );
    assert_eq!(lab.devin.steps(), ["prompt"]);
    // It works already, so waking it does nothing.
    lab.control(&id, json!({ "kind": "wake" })).await.unwrap();
    assert!(lab.devin.steps().is_empty());
    let slept = lab.control(&id, json!({ "kind": "sleep" })).await.unwrap();
    assert_eq!(slept.lifecycle, Lifecycle::Sleeping);
    lab.devin.steps();
    lab.control(&id, json!({ "kind": "wake" })).await.unwrap();
    assert_eq!(lab.devin.prompt(), WAKE);
}

#[tokio::test(start_paused = true)]
async fn a_message_to_a_working_session_says_that_it_is_not_confirmed() {
    let lab = lab(World::default());
    let id = lab.at("running").await;
    lab.devin.world().prompt = Prompt::Silent;
    let sent = lab
        .control(&id, json!({ "kind": "send", "text": "hi" }))
        .await
        .unwrap();
    assert_eq!(sent.lifecycle, Lifecycle::Running);
    assert!(sent.message.unwrap().contains("not confirmed"));
    lab.devin.world().set_status("suspended");
    let lost = lab
        .control(
            &id,
            json!({ "kind": "send", "text": "hi", "allowWake": true }),
        )
        .await;
    assert_eq!(lost.unwrap_err().reason, "unknown_outcome");
}

#[tokio::test(start_paused = true)]
async fn a_raise_checks_the_unit_and_sets_the_limit_before_it_resumes() {
    let lab = lab(World::default());
    let id = lab.at("suspended").await;
    let raise = json!({ "kind": "raiseBudgetAndResume", "maxCostCents": 5050 });
    lab.devin.world().enterprise = true;
    assert_eq!(
        lab.control(&id, raise.clone()).await.unwrap_err().reason,
        "provider_refused"
    );
    assert!(lab.devin.steps().is_empty());
    lab.devin.world().enterprise = false;
    lab.devin.world().limit_refusals = 1;
    lab.control(&id, raise.clone()).await.unwrap_err();
    assert_eq!(lab.devin.steps(), ["set"]);
    let raised = lab.control(&id, raise).await.unwrap();
    assert_eq!(raised.max_cost_cents, Some(5000));
    assert_eq!(lab.devin.steps(), ["set", "prompt"]);
}

#[tokio::test(start_paused = true)]
async fn a_stop_that_devin_ignores_puts_the_session_to_sleep_or_says_so() {
    let lab = lab(World {
        stop_fails: true,
        ..World::default()
    });
    let id = lab.at("running").await;
    let stopped = lab.control(&id, json!({ "kind": "stop" })).await.unwrap();
    assert_eq!(stopped.lifecycle, Lifecycle::Sleeping);
    assert_eq!(lab.devin.steps(), ["stop", "sleep"]);
    // The list can lag, so a stop is sent also when it shows a session at rest.
    lab.control(&id, json!({ "kind": "stop" })).await.unwrap();
    assert_eq!(lab.devin.steps(), ["stop"]);
    lab.devin.world().set_status("running");
    lab.devin.world().sleep_fails = true;
    let lost = lab.control(&id, json!({ "kind": "stop" })).await;
    assert_eq!(lost.unwrap_err().reason, "unknown_outcome");
}

#[tokio::test(start_paused = true)]
async fn a_session_is_found_on_a_later_page_and_a_missing_one_is_not_over() {
    let lab = lab(World::default());
    let id = lab.at("running").await;
    lab.devin.world().others = 120;
    let read = json!({ "kind": "session", "id": id, "refresh": true });
    assert_eq!(
        lab.session(read.clone()).await.unwrap().lifecycle,
        Lifecycle::Running
    );
    lab.devin.world().sessions.clear();
    let unread = lab.session(read).await.unwrap_err();
    assert_eq!(
        (unread.reason.as_str(), unread.retryable),
        ("provider_unreachable", true)
    );
    assert_eq!(lab.rows().await[0].lifecycle, Lifecycle::Running);
}

#[tokio::test(start_paused = true)]
async fn repositories_are_checked_with_the_organization_of_a_start() {
    let lab = lab(World {
        asks_client: true,
        ..World::default()
    });
    let ask = json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": [
        { "remoteUrl": "https://github.com/acme/app" }, { "remoteUrl": "https://github.com/acme/other" }] } });
    let CloudAgentResult::Preflight { preflight } = lab.run(ask).await.unwrap() else {
        panic!("not a preflight")
    };
    let access: Vec<_> = (preflight.repo_results.iter())
        .map(|result| (result.access.as_str(), result.action_url.as_deref()))
        .collect();
    let page = "https://app.devin.ai/org/a/settings/integrations";
    assert_eq!(
        access,
        [
            ("accessible", None),
            ("reauth_or_install_needed", Some(page))
        ]
    );
    // The program asked for a terminal and got none.
    let world = lab.devin.world();
    assert_eq!(world.client_answers[0]["error"]["code"], -32601);
    let offered = &world.log[0].1["clientCapabilities"];
    assert_eq!(
        offered,
        &json!({ "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false })
    );
    assert_eq!(world.log[0].1["protocolVersion"], 1);
}

#[tokio::test(start_paused = true)]
async fn a_stop_right_after_a_wake_is_sent_although_the_list_lags() {
    // Accepted, and with an outcome nobody knows.
    for (kind, text) in [("wake", None), ("send", Some("hi"))] {
        let lab = lab(World::default());
        let id = lab.at("suspended").await;
        lab.devin.world().lag = 100;
        let mut step = json!({ "kind": kind });
        if let Some(text) = text {
            step["text"] = json!(text);
            step["allowWake"] = json!(true);
        }
        let lost = lab.control(&id, step).await.unwrap_err();
        assert_eq!(lost.reason, "unknown_outcome");
        assert_eq!(lab.rows().await[0].lifecycle, Lifecycle::Unconfirmed);
        // A look in between shows the old state.
        let read = json!({ "kind": "session", "id": id, "refresh": true });
        assert_eq!(
            lab.session(read).await.unwrap().lifecycle,
            Lifecycle::Sleeping
        );
        lab.devin.steps();
        lab.devin.world().lag = 3;
        let stopped = lab.control(&id, json!({ "kind": "stop" })).await.unwrap();
        assert_eq!(lab.devin.steps(), ["stop"], "{kind}");
        assert_eq!(stopped.lifecycle, Lifecycle::Expired);
    }
}

#[tokio::test(start_paused = true)]
async fn a_limit_is_set_over_a_new_connection_when_the_first_one_ends() {
    let lab = lab(World {
        hangs_up: true,
        ..World::default()
    });
    let _ = lab.spawn(json!({ "maxCostCents": 500 })).await;
    // discipline-allow: test-fixed-sleep paused test clock, no real wait
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert_eq!(lab.rows().await[0].max_cost_cents, Some(500));
    assert_eq!(lab.devin.steps(), ["prompt", "set"]);
}

#[tokio::test(start_paused = true)]
async fn a_program_that_stops_reading_does_not_keep_the_session_busy() {
    let lab = lab(World {
        deaf: true,
        ..World::default()
    });
    let long = "a".repeat(100_000);
    let lost = lab.spawn(json!({ "prompt": long })).await.unwrap_err();
    assert_eq!(lost.reason, "unknown_outcome");
    let id = lab.rows().await.remove(0).id;
    lab.devin.world().sessions.push(status("running"));
    let stopped = lab.control(&id, json!({ "kind": "stop" })).await.unwrap();
    assert_eq!(stopped.lifecycle, Lifecycle::Expired);
}

#[tokio::test(start_paused = true)]
async fn an_error_to_a_message_is_never_a_success() {
    let lab = lab(World::default());
    let id = lab.at("running").await;
    lab.devin.world().prompt = Prompt::BreaksAfterStart(-32603);
    let lost = lab
        .control(&id, json!({ "kind": "send", "text": "hi" }))
        .await
        .unwrap_err();
    assert_eq!(lost.reason, "unknown_outcome");
    assert!(lost.message.contains("The turn was aborted"));
}

#[tokio::test(start_paused = true)]
async fn repositories_that_a_later_choice_drops_refuse_the_start() {
    let lab = lab(World {
        system_drops_repos: true,
        ..World::default()
    });
    let start = json!({ "repos": app(), "operatingSystem": "macos" });
    assert_eq!(lab.spawn(start).await.unwrap_err().reason, "access_refused");
    assert!(lab.devin.steps().is_empty());
}

#[test]
fn only_a_clear_no_counts_as_dollars() {
    assert!(says_self_serve(
        "Account:\n  Plan:        Pro\n  Enterprise:  no\n"
    ));
    for unclear in [
        "",
        "Enterprise: yes",
        "Enterprise:",
        "Plan: no",
        "not signed in",
    ] {
        assert!(!says_self_serve(unclear), "{unclear}");
    }
}

/// A program that writes down how it was started and then speaks just enough of the protocol.
#[cfg(unix)]
#[tokio::test]
async fn the_accounts_own_program_runs_in_an_empty_folder_with_the_accounts_variables() {
    use std::os::unix::fs::PermissionsExt;

    struct Own(std::path::PathBuf);
    impl CloudAccounts for Own {
        fn accounts(&self, rule: &CloudAccountRule) -> Vec<CloudAccountRow> {
            Accounts.accounts(rule)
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
            Ok("devin".into())
        }
        fn target(&self, id: &str) -> Result<ProviderTarget, String> {
            Accounts.target(id)
        }
        fn agent_command<'a>(
            &'a self,
            _: &'a str,
        ) -> goat2_host_engines::providers::InstalledCommand<'a> {
            let command = goat2_engine_api::LaunchSpec {
                binary: Some(self.0.clone()),
                args: vec!["--quiet".into(), "acp".into()],
                ..Default::default()
            };
            Box::pin(async { Ok(command) })
        }
        fn secret_setting(&self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn stored_secrets(&self) -> Vec<String> {
            Vec::new()
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("my-devin");
    let notes = dir.path().join("notes");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" \"$XDG_DATA_HOME\" \"$(ls -A | wc -l | tr -d ' ')\" \"$PWD\" > '{}'\nread line\n\
         echo '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1}}}}'\nread line\n",
        notes.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let accounts = Own(program);
    let mut target = Accounts.target("devin").unwrap();
    target.launch = Some(goat2_engine_api::LaunchSpec {
        env: [(
            "XDG_DATA_HOME".to_owned(),
            "/accounts/devin/data".to_owned(),
        )]
        .into(),
        ..Default::default()
    });
    let call = DriverCall::new(
        CloudAgentProviderIdKnown::Devin,
        "devin",
        target,
        &accounts,
        CloudWakePolicy::ReadOnlyCached,
        Instant::now() + Duration::from_secs(20),
    );
    let line = Cli.line(&call).await.unwrap();
    let acp = line.open(call.deadline).await.expect("the program answers");
    let notes = std::fs::read_to_string(&notes).unwrap();
    let [args, data, files, folder] = notes.lines().collect::<Vec<_>>()[..] else {
        panic!("{notes}")
    };
    assert_eq!(args, "--quiet acp --cloud --process-model=in-process");
    assert_eq!(data, "/accounts/devin/data");
    assert_eq!(files, "0");
    drop(acp);
    assert!(!std::path::Path::new(folder).exists());
}

impl Lab {
    /// The models the account offers itself. None: the ones of the provider's entry.
    async fn own_models(&self) -> Option<Vec<CloudAgentModel>> {
        let answer = self.run(json!({ "kind": "overview" })).await.unwrap();
        let CloudAgentResult::Overview { mut providers } = answer else {
            panic!("not an overview: {answer:?}")
        };
        let own = providers.remove(0).accounts.remove(0).capabilities;
        own.map(|own| own.models)
    }
}

fn model(id: &str, label: &str, efforts: &[&str]) -> CloudAgentModel {
    CloudAgentModel {
        id: id.into(),
        label: Some(label.into()),
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    }
}

#[tokio::test(start_paused = true)]
async fn the_models_devin_offered_are_shown_with_their_effort_levels() {
    let lab = lab(World::default());
    assert_eq!(lab.own_models().await, None);
    assert!(
        lab.devin.world().log.is_empty(),
        "an overview asks no provider"
    );
    let ask =
        json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": app() } });
    lab.run(ask).await.unwrap();
    let own = lab.own_models().await.unwrap();
    let expected = [
        model("devin-auto", "Fusion", &[]),
        model("swe-low", "swe", &["Low", "High"]),
    ];
    assert_eq!(own, expected);
    // Every offered pair is one a start takes.
    let (picked, effort) = (&own[1].id, &own[1].efforts[1]);
    lab.spawn(json!({ "model": picked, "effort": effort }))
        .await
        .unwrap();
    let taken = (lab.devin.world().log.iter())
        .find(|(_, params)| params["configId"] == "devin_version")
        .map(|(_, params)| params["value"].clone());
    assert_eq!(taken, Some(json!("swe-high")));
}

#[tokio::test(start_paused = true)]
async fn a_start_also_shows_what_devin_offers() {
    let lab = lab(World::default());
    lab.spawn(json!({})).await.unwrap();
    assert_eq!(lab.own_models().await.unwrap().len(), 2);
}

#[test]
fn variants_of_one_group_are_one_model() {
    let value = |id: &str, name: &str, group: &str, label: &str| {
        json!({ "value": id, "name": name,
            "_meta": { "cognition.ai/group": group, "cognition.ai/groupLabel": label } })
    };
    let options = Options(vec![
        json!({ "id": "devin_version", "currentValue": "b-high", "options": [
        value("a-low", "Alpha 1.6 (Low)", "a", "Low"),
        value("b-low", "Beta", "b", "Low"),
        value("a-max", "Alpha 1.6 (Max)", "a", "Max"),
        value("b-high", "Beta Thinking", "b", "High"),
        value("c-only", "Gamma", "c", "Medium"),
        { "value": "d", "name": "Delta" },
        { "value": "", "name": "Nothing" },
    ] }),
    ]);
    let expected = [
        model("a-low", "Alpha 1.6", &["Low", "Max"]),
        // The variant the account uses now is the one a start without an effort gets.
        model("b-high", "b", &["Low", "High"]),
        model("c-only", "Gamma", &[]),
        model("d", "Delta", &[]),
    ];
    assert_eq!(start::models(&options), expected);
}
