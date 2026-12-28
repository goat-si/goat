use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    CloudAgentAccessBasis, CloudAgentCapabilities, CloudAgentControl, CloudAgentGithubAccess,
    CloudAgentLifecycle as Lifecycle, CloudAgentModel, CloudAgentProviderIdKnown as Provider,
    CloudAgentProviderOverview, CloudAgentRepoAccess, CloudAgentRepoVisibility, CloudAgentRequest,
    CloudAgentResult, CloudAgentSessionState, CloudAgentSpawnRequest, CommandError, MachineRef,
    ProviderInstanceId,
};
use goat2_engine_api::ProviderTarget;
use goat2_host_engines::providers::account_start::AccountRefusal;
use goat2_host_engines::providers::cloud_accounts::{CloudAccountRow, CloudAccountRule};
use goat2_host_ports::cloud::{CloudAccounts, CloudCall, CloudRuntimePort};
use serde_json::json;

use super::CloudRuntimeDispatch;
use super::repos::Repository;
use super::sessions::SessionRow;
use crate::drivers::{
    self, CloudAgentDriver, CloudWakePolicy, DriverCall, DriverError, ProbedRepo, SessionUpdate,
};

const STORED: &str = "stored-secret-1234567890";
const READ_BY_DRIVER: &str = "token-from-the-clis-own-file";

/// Two open accounts, "one" first, and a closed one.
#[derive(Default)]
struct Accounts {
    none: bool,
    /// Every account takes no new work.
    paused: AtomicBool,
    /// The host's provider policy forbids every account.
    forbidden: AtomicBool,
    /// What each account's own program lists.
    models: Vec<(&'static str, Vec<CloudAgentModel>)>,
    /// Every account was signed in once more.
    signed_in_again: AtomicBool,
    /// The accounts are signed in once more right after their next target was read.
    signs_in_after_target: AtomicBool,
}

fn refusal(reason: &'static str) -> AccountRefusal {
    AccountRefusal {
        reason,
        message: reason.into(),
        retry_at: None,
        retryable: false,
    }
}

impl CloudAccounts for Accounts {
    fn accounts(&self, _: &CloudAccountRule) -> Vec<CloudAccountRow> {
        if self.none {
            return Vec::new();
        }
        let generation = 1 + u8::from(self.signed_in_again.load(Ordering::SeqCst));
        let row = |id: &str, status: &str, has_credential| CloudAccountRow {
            instance_id: id.into(),
            display_name: None,
            health: serde_json::from_value(
                json!({ "status": status, "credentialGeneration": generation }),
            )
            .unwrap(),
            has_credential,
        };
        vec![
            row("one", "open", true),
            row("two", "open", true),
            row("shut", "closed", true),
            row("keyless", "open", false),
        ]
    }
    fn models(&self, id: &str) -> Vec<CloudAgentModel> {
        let own = self.models.iter().find(|(account, _)| *account == id);
        own.map(|(_, models)| models.clone()).unwrap_or_default()
    }
    fn check(&self, _: &CloudAccountRule, id: &str) -> Result<(), AccountRefusal> {
        match id {
            _ if self.paused.load(Ordering::SeqCst) => Err(refusal("account_paused")),
            "one" | "two" => Ok(()),
            "shut" => Err(refusal("account_closed")),
            _ => Err(refusal("account_not_found")),
        }
    }
    fn check_session(&self, _: &CloudAccountRule, id: &str) -> Result<(), AccountRefusal> {
        match id {
            "one" | "two" | "shut" => Ok(()),
            _ => Err(refusal("account_not_found")),
        }
    }
    fn check_cost(&self, _: &str) -> Result<(), AccountRefusal> {
        if self.forbidden.load(Ordering::SeqCst) {
            return Err(refusal("provider_unavailable"));
        }
        Ok(())
    }
    fn select(&self, _: &CloudAccountRule) -> Result<String, AccountRefusal> {
        if self.paused.load(Ordering::SeqCst) {
            return Err(refusal("no_open_account"));
        }
        Ok("one".into())
    }
    fn target(&self, id: &str) -> Result<ProviderTarget, String> {
        if self.signs_in_after_target.load(Ordering::SeqCst) {
            self.signed_in_again.store(true, Ordering::SeqCst);
        }
        Ok(ProviderTarget {
            instance_id: ProviderInstanceId::new(id.to_owned()),
            launch: (id == "two").then(|| goat2_engine_api::LaunchSpec {
                env: [("CLOUD_KEY".to_owned(), "key-of-two".to_owned())].into(),
                ..Default::default()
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
        vec![STORED.into()]
    }
}

type Said = Result<SessionUpdate, DriverError>;

/// A provider that says what it is told to, and notes who called and how.
#[derive(Default)]
struct Scripted {
    says: Mutex<Option<Said>>,
    takes: Mutex<Duration>,
    calls: Mutex<Vec<(&'static str, String, CloudWakePolicy)>>,
    /// The accounts that reach acme/private.
    reach: Vec<&'static str>,
    /// What a start and a control do around their answer.
    acts: Mutex<Option<Act>>,
    /// Messages that would have reached the provider.
    sent: AtomicUsize,
    variable: Option<&'static str>,
    /// It keeps sessions awake and takes a cost limit.
    full: bool,
    /// Its machines do not sleep.
    sleepless: bool,
    /// The cloud names a model of its own for each account it is asked about.
    names_models: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Act {
    /// Names the session, then sends a message after the script's time.
    NamesThenSends,
    /// Names the session and leaves a task that sets the limit after the request ended.
    SettlesLater,
}

impl Scripted {
    fn will(&self, said: Said) {
        *self.says.lock().unwrap() = Some(said);
    }
    fn calls(&self) -> Vec<(&'static str, String, CloudWakePolicy)> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
    fn name_models(&self, call: &DriverCall<'_>) {
        if self.names_models {
            call.keep_secret(READ_BY_DRIVER);
            let mut named = model(&format!("cloud-of-{}", call.account_id), &["low", "high"]);
            named.label = Some(format!("Model {READ_BY_DRIVER}"));
            // What nobody can choose, or choose twice, is left out.
            named.efforts.extend(["", " ", "low"].map(str::to_owned));
            let again = model(&named.id, &["max"]);
            call.learn_models(vec![named, model("", &["low"]), again]);
        }
    }
    async fn say(&self, what: &'static str, call: &DriverCall<'_>) -> Said {
        call.keep_secret(READ_BY_DRIVER);
        self.name_models(call);
        let note = (what, call.account_id.clone(), call.wake);
        self.calls.lock().unwrap().push(note);
        let takes = *self.takes.lock().unwrap();
        let act = *self.acts.lock().unwrap();
        if act.is_some() {
            call.started("devin-abc123def456").await;
        }
        if act == Some(Act::SettlesLater) {
            let record = call.record.clone().unwrap();
            tokio::spawn(async move {
                // discipline-allow: test-fixed-sleep paused test clock, no real wait
                tokio::time::sleep(takes + Duration::from_secs(2)).await;
                let limit = SessionUpdate {
                    max_cost_cents: Some(500),
                    message: Some(format!("limit set {STORED}")),
                    ..SessionUpdate::default()
                };
                record.settle(limit).await;
            });
        }
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(takes).await;
        if act == Some(Act::NamesThenSends) {
            call.may_send()?;
            self.sent.fetch_add(1, Ordering::SeqCst);
        }
        self.says
            .lock()
            .unwrap()
            .clone()
            .expect("a scripted answer")
    }
}

#[async_trait]
impl CloudAgentDriver for Scripted {
    fn provider(&self) -> Provider {
        Provider::Devin
    }
    fn credential_rule(&self) -> CloudAccountRule {
        CloudAccountRule {
            driver: "scripted",
            registry_agent: None,
            secret_setting: None,
        }
    }
    fn asks_account(&self) -> bool {
        self.variable.is_some()
    }
    fn missing(&self, target: &ProviderTarget) -> Option<&'static str> {
        let name = self.variable?;
        let has = drivers::variable(target, name).is_some();
        (!has).then_some("has no CLOUD_KEY variable.")
    }
    fn capabilities(&self) -> Option<CloudAgentCapabilities> {
        Some(CloudAgentCapabilities {
            operating_systems: vec!["linux".into()],
            vm_presets: Vec::new(),
            models: Vec::new(),
            github_access: CloudAgentGithubAccess::ProviderApp,
            steer: true,
            sleep: !self.sleepless,
            keep_awake: self.full,
            spending_limit: self.full,
            resource_samples: false,
            send: None,
            stop: None,
            timeline: None,
            read_status: None,
        })
    }
    async fn probe_repos(
        &self,
        call: &DriverCall<'_>,
        repos: &[Repository],
    ) -> Result<Vec<ProbedRepo>, DriverError> {
        let note = ("probe", call.account_id.clone(), call.wake);
        self.calls.lock().unwrap().push(note);
        self.name_models(call);
        let takes = *self.takes.lock().unwrap();
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(takes).await;
        let reached = |repo: &Repository| {
            repo.name() != "private" || self.reach.contains(&call.account_id.as_str())
        };
        let probed = |repo| {
            let reached = reached(repo);
            ProbedRepo {
                access: if reached {
                    CloudAgentRepoAccess::Accessible
                } else {
                    CloudAgentRepoAccess::ReauthOrInstallNeeded
                },
                basis: reached.then_some(CloudAgentAccessBasis::InstallationSelected),
                visibility: CloudAgentRepoVisibility::Private,
                action_url: Some(if repo.name() == "odd" {
                    "https://evil.test/apps/devin".into()
                } else {
                    "https://github.com/apps/devin/installations/new".into()
                }),
            }
        };
        Ok(repos.iter().map(probed).collect())
    }
    async fn spawn(
        &self,
        call: &DriverCall<'_>,
        _: &CloudAgentSpawnRequest,
        _: &[Repository],
    ) -> Said {
        self.say("spawn", call).await
    }
    async fn read_session(&self, call: &DriverCall<'_>, _: &SessionRow) -> Said {
        self.say("read", call).await
    }
    async fn control(&self, call: &DriverCall<'_>, _: &SessionRow, _: &CloudAgentControl) -> Said {
        self.say("control", call).await
    }
}

fn model(id: &str, efforts: &[&str]) -> CloudAgentModel {
    CloudAgentModel {
        id: id.into(),
        label: None,
        efforts: efforts.iter().map(|effort| (*effort).to_owned()).collect(),
    }
}

/// The models of each account with something of its own, by account.
fn own_models(provider: &CloudAgentProviderOverview) -> Vec<(&str, Vec<String>)> {
    let accounts = provider.accounts.iter().filter_map(|account| {
        let own = account.capabilities.as_ref()?;
        let shown = |model: &CloudAgentModel| format!("{} {}", model.id, model.efforts.join(","));
        let models = own.models.iter().map(shown).collect();
        Some((account.provider_instance_id.as_str(), models))
    });
    accounts.collect()
}

struct Lab {
    driver: Arc<Scripted>,
    runtime: CloudRuntimeDispatch,
    accounts: Accounts,
    dir: tempfile::TempDir,
}

fn lab_with(driver: Scripted) -> Lab {
    let (driver, dir) = (Arc::new(driver), tempfile::tempdir().unwrap());
    let drivers: Vec<Arc<dyn CloudAgentDriver>> = vec![driver.clone()];
    Lab {
        runtime: CloudRuntimeDispatch::with_drivers(dir.path().into(), drivers),
        driver,
        accounts: Accounts::default(),
        dir,
    }
}

fn lab() -> Lab {
    lab_with(Scripted::default())
}

fn full_lab() -> Lab {
    lab_with(Scripted {
        full: true,
        ..Scripted::default()
    })
}

impl Lab {
    async fn run(&self, request: serde_json::Value) -> Result<CloudAgentResult, CommandError> {
        let call = CloudCall {
            accounts: &self.accounts,
            holder: Some(serde_json::from_value(json!({ "nodeId": "n1", "name": "Mac" })).unwrap()),
        };
        let request: CloudAgentRequest = serde_json::from_value(request).unwrap();
        self.runtime.run(call, &request).await
    }
    async fn session(
        &self,
        request: serde_json::Value,
    ) -> Result<CloudAgentSessionState, CommandError> {
        match self.run(request).await? {
            CloudAgentResult::Session { session, .. } => Ok(*session),
            other => panic!("not a session: {other:?}"),
        }
    }
    async fn sessions(&self) -> Vec<CloudAgentSessionState> {
        match self.run(json!({ "kind": "sessions" })).await.unwrap() {
            CloudAgentResult::Sessions { sessions, .. } => sessions,
            other => panic!("not a list: {other:?}"),
        }
    }
    async fn overview(&self) -> CloudAgentProviderOverview {
        match self.run(json!({ "kind": "overview" })).await.unwrap() {
            CloudAgentResult::Overview { mut providers } => providers.remove(0),
            other => panic!("not an overview: {other:?}"),
        }
    }
    /// A session the provider reported in lifecycle.
    async fn started(&self, lifecycle: Lifecycle) -> String {
        self.driver.will(Ok(SessionUpdate {
            lifecycle: Some(lifecycle),
            session_id: Some("devin-abc123def456".into()),
            ..SessionUpdate::default()
        }));
        let id = self.session(spawn()).await.unwrap().id;
        self.driver.calls();
        id
    }
    /// The session file as text.
    fn file(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("cloud/sessions.json")).unwrap()
    }
}

fn named() -> SessionUpdate {
    SessionUpdate {
        session_id: Some("devin-abc123def456".into()),
        ..SessionUpdate::default()
    }
}

fn spawn() -> serde_json::Value {
    json!({ "kind": "spawn", "input": {
        "providerId": "devinCloud", "prompt": "Fix it",
        "repos": [{ "remoteUrl": "https://me:hunter2-token@github.com/acme/app.git", "branch": "main" }],
    }})
}

fn control(id: &str, control: serde_json::Value) -> serde_json::Value {
    json!({ "kind": "control", "id": id, "control": control })
}

#[tokio::test(start_paused = true)]
async fn a_start_is_listed_with_its_account_repository_and_page() {
    let lab = lab();
    lab.driver.will(Ok(SessionUpdate {
        lifecycle: Some(Lifecycle::Running),
        session_id: Some("devin-abc123def456".into()),
        pull_request_url: Some("https://evil.test/a/b/pull/1".into()),
        ..SessionUpdate::default()
    }));
    let started = lab.session(spawn()).await.unwrap();
    let page = "https://app.devin.ai/sessions/abc123def456";
    assert_eq!(started.url.as_deref(), Some(page));
    assert_eq!(started.provider_instance_id.as_str(), "one");
    assert_eq!(started.repository.as_deref(), Some("github.com/acme/app"));
    assert_eq!(started.pull_request_url, None);
    assert!(started.active_run_id.is_some());
    assert_eq!(lab.sessions().await, [started]);
    assert_eq!(
        lab.driver.calls(),
        [("spawn", "one".into(), CloudWakePolicy::AllowWake)]
    );
    assert!(!lab.file().contains("hunter2") && !lab.file().contains("Fix it"));
}

#[tokio::test(start_paused = true)]
async fn a_start_without_an_answer_is_listed_as_unknown() {
    let lost = Err(DriverError::Unconfirmed("The connection was cut.".into()));
    // An answer that names no session leaves nothing to read or stop.
    let unnamed = Ok(SessionUpdate::default());
    for (says, takes) in [(lost, 0), (unnamed, 0), (Ok(named()), 60)] {
        let lab = lab();
        lab.driver.will(says);
        *lab.driver.takes.lock().unwrap() = Duration::from_secs(takes);
        let before = tokio::time::Instant::now();
        let error = lab.session(spawn()).await.unwrap_err();
        assert!(before.elapsed() <= Duration::from_secs(20));
        assert_eq!(error.reason, "unknown_outcome");
        let [row] = &lab.sessions().await[..] else {
            panic!("one row")
        };
        assert_eq!(error.details, Some(json!({ "id": row.id })));
        assert_eq!(row.lifecycle, Lifecycle::Unconfirmed);
        assert_eq!(row.active_run_id, None);
        assert_eq!(row.url.as_deref(), Some("https://app.devin.ai/sessions"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_start_whose_caller_goes_away_is_listed_as_unknown() {
    let lab = lab();
    lab.driver.will(Ok(named()));
    *lab.driver.takes.lock().unwrap() = Duration::from_secs(10);
    let cut = tokio::time::timeout(Duration::from_secs(1), lab.session(spawn())).await;
    assert!(cut.is_err());
    assert_eq!(lab.sessions().await[0].lifecycle, Lifecycle::Unconfirmed);
    // The file says the same soon after.
    let limit = tokio::time::Instant::now() + Duration::from_secs(10);
    while !lab.file().contains(r#""lifecycle":"unknown""#) {
        // discipline-allow: test-wall-clock paused test clock, no real wait
        assert!(tokio::time::Instant::now() < limit, "{}", lab.file());
        // discipline-allow: test-fixed-sleep bounded poll of a condition
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_refused_start_leaves_no_row() {
    for (error, reason) in [
        (DriverError::Refused("no".into()), "provider_refused"),
        (DriverError::AccessRefused("no".into()), "access_refused"),
        (
            DriverError::RateLimited {
                retry_after: Some(Duration::from_secs(9)),
                message: "wait".into(),
            },
            "rate_limited",
        ),
    ] {
        let lab = lab();
        lab.driver.will(Err(error));
        let error = lab.session(spawn()).await.unwrap_err();
        assert_eq!(error.reason, reason);
        assert_eq!(lab.sessions().await, []);
    }
}

#[tokio::test(start_paused = true)]
async fn a_start_needs_a_usable_account_and_a_github_repository() {
    let mut lab = lab();
    let with = |field: &str, value: serde_json::Value| {
        let mut request = spawn();
        request["input"][field] = value;
        request
    };
    let cases = [
        (with("providerInstanceId", json!("shut")), "account_closed"),
        (
            with("providerInstanceId", json!("other")),
            "account_not_found",
        ),
        (with("providerId", json!("claudeCloud")), "not_available"),
        (with("maxCostCents", json!(500)), "not_supported"),
        (with("repos", json!([{}])), "no_github_remote"),
    ];
    for (request, reason) in cases {
        assert_eq!(lab.run(request).await.unwrap_err().reason, reason);
    }
    let retired = with("providerId", json!("cursorCloud"));
    assert!(serde_json::from_value::<CloudAgentRequest>(retired).is_err());
    lab.accounts.none = true;
    assert_eq!(lab.run(spawn()).await.unwrap_err().reason, "connect");
    assert_eq!(lab.driver.calls(), []);
    assert!(!lab.dir.path().join("cloud").exists());
}

#[tokio::test(start_paused = true)]
async fn nothing_starts_when_the_list_cannot_be_saved() {
    let lab = lab();
    assert_eq!(lab.sessions().await, []);
    std::fs::write(lab.dir.path().join("cloud"), "in the way").unwrap();
    assert_eq!(lab.run(spawn()).await.unwrap_err().reason, "internal");
    assert_eq!(lab.driver.calls(), []);
}

#[tokio::test(start_paused = true)]
async fn a_read_never_wakes_a_machine() {
    let lab = lab();
    let id = lab.started(Lifecycle::Sleeping).await;
    let read = |refresh| json!({ "kind": "session", "id": id, "refresh": refresh });
    let known = lab.session(read(false)).await.unwrap();
    assert_eq!(known.active_run_id, None);
    assert_eq!(lab.driver.calls(), []);
    lab.driver.will(Err(DriverError::WouldWake));
    assert_eq!(lab.session(read(true)).await.unwrap(), known);
    let quiet = CloudWakePolicy::ReadOnlyCached;
    assert_eq!(lab.driver.calls(), [("read", "one".into(), quiet)]);
}

#[tokio::test(start_paused = true)]
async fn only_a_step_that_says_so_wakes_a_machine() {
    let lab = lab();
    let id = lab.started(Lifecycle::Sleeping).await;
    let send = |wake| {
        control(
            &id,
            json!({ "kind": "send", "text": "hi", "allowWake": wake }),
        )
    };
    assert_eq!(lab.run(send(false)).await.unwrap_err().reason, "would_wake");
    assert_eq!(lab.driver.calls(), []);
    let step = |kind| control(&id, json!({ "kind": kind }));
    let (wakes, quiet) = (CloudWakePolicy::AllowWake, CloudWakePolicy::ReadOnlyCached);
    for (request, policy) in [
        (send(true), wakes),
        (step("wake"), wakes),
        (step("sleep"), quiet),
        (step("stop"), quiet),
    ] {
        lab.session(request).await.unwrap();
        assert_eq!(lab.driver.calls(), [("control", "one".into(), policy)]);
    }
    let refused = lab.run(step("keepAwake")).await.unwrap_err();
    assert_eq!(refused.reason, "not_supported");
}

#[tokio::test(start_paused = true)]
async fn a_slow_read_does_not_undo_a_later_step() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    let second = Duration::from_secs(1);
    *lab.driver.takes.lock().unwrap() = second * 5;
    let read = lab.session(json!({ "kind": "session", "id": id, "refresh": true }));
    let stop = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(second).await;
        *lab.driver.takes.lock().unwrap() = Duration::ZERO;
        lab.driver.will(Ok(SessionUpdate {
            lifecycle: Some(Lifecycle::Expired),
            ..SessionUpdate::default()
        }));
        let stopped = lab.session(control(&id, json!({ "kind": "stop" }))).await;
        lab.driver.will(Ok(SessionUpdate {
            lifecycle: Some(Lifecycle::Running),
            ..SessionUpdate::default()
        }));
        stopped
    };
    let (read, stopped) = tokio::join!(read, stop);
    assert_eq!(stopped.unwrap().lifecycle, Lifecycle::Expired);
    assert_eq!(read.unwrap().lifecycle, Lifecycle::Expired);
}

/// A message is sent, then a stop. The stop answers first.
#[tokio::test(start_paused = true)]
async fn a_slow_message_does_not_undo_a_later_stop() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    let second = Duration::from_secs(1);
    *lab.driver.takes.lock().unwrap() = second * 5;
    let send = lab.session(control(&id, json!({ "kind": "send", "text": "hi" })));
    let stop = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(second).await;
        *lab.driver.takes.lock().unwrap() = Duration::ZERO;
        let says = |lifecycle| {
            lab.driver.will(Ok(SessionUpdate {
                lifecycle: Some(lifecycle),
                ..SessionUpdate::default()
            }));
        };
        says(Lifecycle::Expired);
        let stopped = lab.session(control(&id, json!({ "kind": "stop" }))).await;
        says(Lifecycle::Running);
        stopped
    };
    let (sent, stopped) = tokio::join!(send, stop);
    assert_eq!(stopped.unwrap().lifecycle, Lifecycle::Expired);
    let sent = sent.unwrap();
    assert_eq!(
        (sent.lifecycle, sent.active_run_id),
        (Lifecycle::Expired, None)
    );
    // The next step counts again.
    let sent = lab
        .session(control(&id, json!({ "kind": "send", "text": "hi" })))
        .await;
    assert_eq!(sent.unwrap().lifecycle, Lifecycle::Running);
}

#[tokio::test(start_paused = true)]
async fn a_paused_account_starts_nothing_and_its_sessions_can_still_be_stopped() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    lab.accounts.paused.store(true, Ordering::SeqCst);
    assert_eq!(
        lab.run(spawn()).await.unwrap_err().reason,
        "no_open_account"
    );
    let mut request = spawn();
    request["input"]["providerInstanceId"] = json!("one");
    assert_eq!(lab.run(request).await.unwrap_err().reason, "account_paused");
    assert_eq!(lab.driver.calls(), []);
    lab.session(json!({ "kind": "session", "id": id, "refresh": true }))
        .await
        .unwrap();
    for step in ["sleep", "stop"] {
        lab.session(control(&id, json!({ "kind": step })))
            .await
            .unwrap();
    }
    let called: Vec<_> = lab.driver.calls().into_iter().map(|call| call.0).collect();
    assert_eq!(called, ["read", "control", "control"]);
}

#[tokio::test(start_paused = true)]
async fn a_read_without_an_answer_can_be_repeated() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    lab.driver.will(Err(DriverError::Unconfirmed("cut".into())));
    let read = lab
        .run(json!({ "kind": "session", "id": id, "refresh": true }))
        .await;
    let read = read.unwrap_err();
    assert!(read.retryable && read.reason == "provider_unreachable");
    let stop = lab
        .run(control(&id, json!({ "kind": "stop" })))
        .await
        .unwrap_err();
    assert!(!stop.retryable && stop.reason == "unknown_outcome");
}

#[tokio::test(start_paused = true)]
async fn a_session_whose_id_is_not_known_takes_no_control() {
    let lab = lab();
    lab.driver.will(Err(DriverError::Unconfirmed("cut".into())));
    lab.session(spawn()).await.unwrap_err();
    let id = lab.sessions().await[0].id.clone();
    lab.driver.calls();
    let stop = lab.run(control(&id, json!({ "kind": "stop" }))).await;
    assert_eq!(stop.unwrap_err().reason, "session_unconfirmed");
    let gone = lab.run(json!({ "kind": "session", "id": "nope" })).await;
    assert_eq!(gone.unwrap_err().reason, "session_not_found");
    assert_eq!(lab.driver.calls(), []);
}

#[tokio::test(start_paused = true)]
async fn no_credential_leaves_in_an_answer_an_error_or_the_file() {
    let echo = format!("bad key {STORED} and {READ_BY_DRIVER}");
    let lab = lab();
    let errors: [fn(String) -> DriverError; 3] = [
        DriverError::Refused,
        DriverError::AccessRefused,
        DriverError::Unconfirmed,
    ];
    for error in errors {
        lab.driver.will(Err(error(echo.clone())));
        let said = lab.run(spawn()).await.unwrap_err();
        assert!(said.message.contains("bad key"));
        let said = serde_json::to_string(&said).unwrap();
        assert!(!said.contains(STORED) && !said.contains(READ_BY_DRIVER));
    }
    lab.driver.will(Ok(SessionUpdate {
        title: Some(echo.clone()),
        message: Some(READ_BY_DRIVER.into()),
        branch: Some(echo.clone()),
        stream_position: Some(echo),
        ..named()
    }));
    let mut request = spawn();
    request["input"]["title"] = json!(format!("use {STORED}"));
    let started = lab.run(request).await.unwrap();
    let said = serde_json::to_string(&started).unwrap() + &lab.file();
    assert!(
        !said.contains(STORED) && !said.contains(READ_BY_DRIVER),
        "{said}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_preflight_names_other_accounts_that_reach_more() {
    let lab = lab_with(Scripted {
        reach: vec!["two"],
        ..Scripted::default()
    });
    let ask = |repos: serde_json::Value| json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "repos": repos } });
    let url = |name: &str| json!({ "remoteUrl": format!("git@github.com:acme/{name}.git") });
    let repos = json!([url("app"), url("private"), {}, { "remoteUrl": "https://gitlab.com/a/b" }, url("app")]);
    let CloudAgentResult::Preflight { preflight } = lab.run(ask(repos)).await.unwrap() else {
        panic!("not a preflight")
    };
    let access: Vec<_> = (preflight.repo_results.iter())
        .map(|result| result.access.as_str())
        .collect();
    let expected = [
        "accessible",
        "reauth_or_install_needed",
        "scratch_only",
        "no_github_remote",
        "accessible",
    ];
    assert_eq!(access, expected);
    let holder: Option<&MachineRef> = preflight.holder_host.as_ref();
    assert_eq!(holder.unwrap().node_id, "n1");
    assert_eq!(
        preflight.target_remote.as_deref(),
        Some("github.com/acme/app")
    );
    assert_eq!(preflight.access_basis, None);
    let [other] = &preflight.suggested_alternatives[..] else {
        panic!("one alternative")
    };
    assert_eq!(other.provider_instance_id.as_str(), "two");
    assert!(other.covers_all);
    let quiet = CloudWakePolicy::ReadOnlyCached;
    let asked = [
        ("probe", "one".into(), quiet),
        ("probe", "two".into(), quiet),
    ];
    assert_eq!(lab.driver.calls(), asked);

    // Everything is reachable: no other account is asked, and an address that is not on the list is dropped.
    let CloudAgentResult::Preflight { preflight } =
        lab.run(ask(json!([url("odd")]))).await.unwrap()
    else {
        panic!("not a preflight")
    };
    assert_eq!(preflight.repo_results[0].action_url, None);
    assert_eq!(preflight.suggested_alternatives, []);
    assert_eq!(lab.driver.calls(), [("probe", "one".into(), quiet)]);
}

#[tokio::test(start_paused = true)]
async fn a_refused_step_forgets_what_the_account_reached() {
    let lab = lab();
    let ask = json!({ "kind": "preflight", "input": { "providerId": "devinCloud",
        "repos": [{ "remoteUrl": "https://github.com/acme/app" }] } });
    lab.run(ask.clone()).await.unwrap();
    lab.run(ask.clone()).await.unwrap();
    assert_eq!(lab.driver.calls().len(), 1);
    lab.driver
        .will(Err(DriverError::AccessRefused("403".into())));
    lab.run(spawn()).await.unwrap_err();
    lab.driver.calls();
    lab.run(ask).await.unwrap();
    assert_eq!(lab.driver.calls().len(), 1);
}

/// Only lists. A test never starts a driver of [drivers::all]: a real one could start a paid session.
#[tokio::test]
async fn every_provider_of_this_build_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = CloudRuntimeDispatch::new(dir.path().into());
    let accounts = Accounts::default();
    let call = CloudCall {
        accounts: &accounts,
        holder: None,
    };
    let overview = runtime.run(call.clone(), &CloudAgentRequest::Overview {});
    let CloudAgentResult::Overview { providers } = overview.await.unwrap() else {
        panic!("not an overview")
    };
    let ids: Vec<_> = providers.iter().map(|p| p.provider_id.as_str()).collect();
    let expected = [
        "devinCloud",
        "grokCloud",
        "codexCloud",
        "claudeCloud",
        "antigravityCloud",
    ];
    assert_eq!(ids, expected);
    let states: Vec<_> = (providers[0].accounts.iter())
        .map(|account| account.state.as_str())
        .collect();
    assert_eq!(states, ["ready", "ready", "closed", "credential_missing"]);
    assert_eq!(drivers::all().len(), expected.len());
}

/// A provider this build names but cannot run.
struct Declared;

impl CloudAgentDriver for Declared {
    fn provider(&self) -> Provider {
        Provider::Devin
    }
    fn credential_rule(&self) -> CloudAccountRule {
        Scripted::default().credential_rule()
    }
}

#[tokio::test]
async fn a_provider_without_a_working_driver_refuses_a_start() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = CloudRuntimeDispatch::with_drivers(dir.path().into(), vec![Arc::new(Declared)]);
    assert!(!runtime.ready());
    let accounts = Accounts::default();
    let call = CloudCall {
        accounts: &accounts,
        holder: None,
    };
    let request = serde_json::from_value(spawn()).unwrap();
    let refused = runtime.run(call, &request).await.unwrap_err();
    assert_eq!(refused.reason, "not_available");
}

#[tokio::test(start_paused = true)]
async fn a_forbidden_account_takes_no_step_that_adds_cost_and_can_still_be_ended() {
    let lab = full_lab();
    let id = lab.started(Lifecycle::Running).await;
    lab.accounts.forbidden.store(true, Ordering::SeqCst);
    for step in [
        json!({ "kind": "send", "text": "hi" }),
        json!({ "kind": "send", "text": "hi", "allowWake": true }),
        json!({ "kind": "wake" }),
        json!({ "kind": "keepAwake" }),
        json!({ "kind": "raiseBudgetAndResume", "maxCostCents": 900 }),
    ] {
        let refused = lab.session(control(&id, step.clone())).await.unwrap_err();
        assert_eq!(refused.reason, "provider_unavailable", "{step}");
    }
    assert_eq!(lab.driver.calls(), []);
    for step in ["cancelKeepAwake", "sleep", "stop"] {
        lab.session(control(&id, json!({ "kind": step })))
            .await
            .unwrap();
    }
    let read = json!({ "kind": "session", "id": id, "refresh": true });
    lab.session(read).await.unwrap();
    let called: Vec<_> = lab.driver.calls().iter().map(|call| call.0).collect();
    assert_eq!(called, ["control", "control", "control", "read"]);
}

#[tokio::test(start_paused = true)]
async fn a_start_that_is_cut_off_can_be_stopped() {
    let lab = lab();
    *lab.driver.acts.lock().unwrap() = Some(Act::NamesThenSends);
    *lab.driver.takes.lock().unwrap() = Duration::from_secs(60);
    lab.driver.will(Ok(named()));
    let lost = lab.run(spawn()).await.unwrap_err();
    assert_eq!(lost.reason, "unknown_outcome");
    let row = lab.sessions().await.remove(0);
    assert_eq!(row.lifecycle, Lifecycle::Unconfirmed);
    assert_eq!(row.session_id.as_deref(), Some("devin-abc123def456"));
    *lab.driver.takes.lock().unwrap() = Duration::ZERO;
    lab.session(control(&row.id, json!({ "kind": "stop" })))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_limit_is_shown_once_it_holds_also_after_the_request_ended() {
    let lab = full_lab();
    let mut request = spawn();
    request["input"]["maxCostCents"] = json!(500);
    lab.driver.will(Ok(named()));
    let started = lab.session(request.clone()).await.unwrap();
    assert_eq!(started.max_cost_cents, None);

    *lab.driver.acts.lock().unwrap() = Some(Act::SettlesLater);
    *lab.driver.takes.lock().unwrap() = Duration::from_secs(25);
    lab.run(request).await.unwrap_err();
    assert_eq!(lab.sessions().await[0].max_cost_cents, None);
    // discipline-allow: test-fixed-sleep paused test clock, no real wait
    tokio::time::sleep(Duration::from_secs(10)).await;
    let row = lab.sessions().await.remove(0);
    assert_eq!(row.max_cost_cents, Some(500));
    assert!(row.message.unwrap().starts_with("limit set"));
    assert!(!lab.file().contains(STORED));
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_after_a_stop() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    *lab.driver.acts.lock().unwrap() = Some(Act::NamesThenSends);
    let slow = Duration::from_secs(5);
    *lab.driver.takes.lock().unwrap() = slow;
    let send = lab.session(control(&id, json!({ "kind": "send", "text": "hi" })));
    let stop = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        lab.session(control(&id, json!({ "kind": "stop" }))).await
    };
    let (sent, stopped) = tokio::join!(send, stop);
    assert_eq!(sent.unwrap_err().reason, "provider_refused");
    stopped.unwrap();
    // The stop itself is the only step that got through.
    assert_eq!(lab.driver.sent.load(Ordering::SeqCst), 1);

    // A stop that waits too long is refused as busy, and still ends the step before it.
    *lab.driver.takes.lock().unwrap() = slow * 3;
    let send = lab.session(control(&id, json!({ "kind": "send", "text": "hi" })));
    let stop = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        lab.session(control(&id, json!({ "kind": "stop" }))).await
    };
    let (sent, stopped) = tokio::join!(send, stop);
    let stopped = stopped.unwrap_err();
    assert_eq!(
        (stopped.reason.as_str(), stopped.retryable),
        ("session_busy", true)
    );
    assert_eq!(sent.unwrap_err().reason, "provider_refused");
    assert_eq!(lab.driver.sent.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn an_account_without_the_drivers_key_is_never_used() {
    let lab = lab_with(Scripted {
        variable: Some("CLOUD_KEY"),
        ..Scripted::default()
    });
    lab.driver.will(Ok(named()));
    let started = lab.session(spawn()).await.unwrap();
    assert_eq!(started.provider_instance_id.as_str(), "two");
    let mut request = spawn();
    request["input"]["providerInstanceId"] = json!("one");
    let refused = lab.run(request).await.unwrap_err();
    assert_eq!(refused.reason, "credential_missing");
    assert!(refused.message.contains("CLOUD_KEY"));
    let overview = lab.run(json!({ "kind": "overview" })).await.unwrap();
    let CloudAgentResult::Overview { providers } = overview else {
        panic!("not an overview")
    };
    let states: Vec<_> = (providers[0].accounts.iter())
        .map(|account| account.state.as_str())
        .collect();
    let missing = "credential_missing";
    assert_eq!(states, [missing, "ready", missing, missing]);
    let chosen = providers[0].selected_instance_id.as_ref().unwrap();
    assert_eq!(chosen.as_str(), "two");
}

#[tokio::test(start_paused = true)]
async fn a_step_the_provider_does_not_know_ends_no_other_step() {
    let lab = lab_with(Scripted {
        sleepless: true,
        ..Scripted::default()
    });
    let id = lab.started(Lifecycle::Running).await;
    *lab.driver.acts.lock().unwrap() = Some(Act::NamesThenSends);
    *lab.driver.takes.lock().unwrap() = Duration::from_secs(5);
    let send = lab.session(control(&id, json!({ "kind": "send", "text": "hi" })));
    let sleep = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        lab.session(control(&id, json!({ "kind": "sleep" }))).await
    };
    let (sent, slept) = tokio::join!(send, sleep);
    assert_eq!(slept.unwrap_err().reason, "not_supported");
    sent.unwrap();
}

/// Only lists, as [every_provider_of_this_build_is_listed].
#[cfg(unix)]
#[tokio::test]
async fn two_accounts_of_claude_and_codex_each_show_the_models_they_may_use() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = CloudRuntimeDispatch::new(dir.path().into());
    let accounts = Accounts {
        models: vec![
            ("one", vec![model("small", &["low", "high"])]),
            (
                "two",
                vec![model("small", &["low"]), model("big", &["high", "max"])],
            ),
        ],
        ..Accounts::default()
    };
    let call = CloudCall {
        accounts: &accounts,
        holder: None,
    };
    let answer = runtime.run(call, &CloudAgentRequest::Overview {}).await;
    let CloudAgentResult::Overview { providers } = answer.unwrap() else {
        panic!("not an overview")
    };
    for id in ["claudeCloud", "codexCloud"] {
        let provider = (providers.iter().find(|p| p.provider_id.as_str() == id)).unwrap();
        // An account whose program was not asked yet offers what the provider's entry names.
        let expected = [
            ("one", vec!["small low,high".to_owned()]),
            (
                "two",
                vec!["small low".to_owned(), "big high,max".to_owned()],
            ),
        ];
        assert_eq!(own_models(provider), expected, "{id}");
        assert!(
            provider.capabilities.as_ref().unwrap().models.len() > 2,
            "{id}"
        );
        let own = provider.accounts[0].capabilities.as_ref().unwrap();
        let shared = provider.capabilities.as_ref().unwrap();
        assert_eq!(own.vm_presets, shared.vm_presets, "{id}");
    }
    // The programs of these accounts list models of this machine, which are not the ones of the cloud.
    for id in ["devinCloud", "antigravityCloud"] {
        let provider = (providers.iter().find(|p| p.provider_id.as_str() == id)).unwrap();
        assert_eq!(own_models(provider), [], "{id}");
    }
}

#[tokio::test(start_paused = true)]
async fn models_the_cloud_named_are_offered_until_the_account_is_signed_in_again() {
    let lab = lab_with(Scripted {
        names_models: true,
        reach: vec!["one", "two"],
        ..Scripted::default()
    });
    assert_eq!(own_models(&lab.overview().await), []);
    // An overview asks no provider.
    assert_eq!(lab.driver.calls(), []);
    let check = |account: &str| {
        json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "providerInstanceId": account,
            "repos": [{ "remoteUrl": "https://github.com/acme/private" }] } })
    };
    lab.run(check("two")).await.unwrap();
    let seen = lab.overview().await;
    let expected = [("two", vec!["cloud-of-two low,high".to_owned()])];
    assert_eq!(own_models(&seen), expected);
    let text = serde_json::to_string(&seen).unwrap();
    assert!(!text.contains(READ_BY_DRIVER), "{text}");

    lab.accounts.signed_in_again.store(true, Ordering::SeqCst);
    assert_eq!(own_models(&lab.overview().await), []);
}

/// A person signs in again while a check, and a start, still run with the sign-in before.
#[tokio::test(start_paused = true)]
async fn models_named_for_an_earlier_sign_in_are_never_offered() {
    let names = || Scripted {
        names_models: true,
        reach: vec!["one"],
        ..Scripted::default()
    };
    let lab = lab_with(names());
    *lab.driver.takes.lock().unwrap() = Duration::from_secs(5);
    let check = json!({ "kind": "preflight", "input": { "providerId": "devinCloud", "providerInstanceId": "one",
        "repos": [{ "remoteUrl": "https://github.com/acme/private" }] } });
    // The app says so while the provider is asked. The host counts no other sign-in, as for a program that signed in by itself.
    let signed_in = async {
        // discipline-allow: test-fixed-sleep paused test clock, no real wait
        tokio::time::sleep(Duration::from_secs(1)).await;
        lab.run(json!({ "kind": "invalidatePreflight", "reason": "signed_in" }))
            .await
    };
    let (checked, forgotten) = tokio::join!(lab.run(check), signed_in);
    checked.unwrap();
    forgotten.unwrap();
    assert_eq!(own_models(&lab.overview().await), []);

    let lab = lab_with(names());
    lab.accounts
        .signs_in_after_target
        .store(true, Ordering::SeqCst);
    lab.driver.will(Ok(named()));
    lab.session(spawn()).await.unwrap();
    assert_eq!(own_models(&lab.overview().await), []);
}

#[tokio::test(start_paused = true)]
async fn a_start_also_tells_the_models() {
    let lab = lab_with(Scripted {
        names_models: true,
        ..Scripted::default()
    });
    lab.driver.will(Ok(named()));
    lab.session(spawn()).await.unwrap();
    let expected = [("one", vec!["cloud-of-one low,high".to_owned()])];
    assert_eq!(own_models(&lab.overview().await), expected);
}

#[path = "conversation_tests.rs"]
mod conversation_tests;
