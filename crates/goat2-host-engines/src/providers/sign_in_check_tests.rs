//! A stand-in driver keeps each sign-in in the folder the real driver would use, so "the sibling stays signed in" is
//! read from the folder and not from a call count. Where a sign-in lives is asked of the real Codex and Claude
//! drivers. Nothing here starts a process.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use goat2_contracts::{ProviderAccountEdit, ProviderAuthFailureReason, ProviderAuthResponse};
use goat2_host_kit::settings::SettingsStore;
use goat2_host_store::{LaneAStore, ThreadStore};
use tokio::sync::Semaphore;

use super::super::account_edit::{DefaultRefusal, EditRefusal};
use super::super::auth::{auth_terminal, idle_auth};
use super::super::refresh::status_only;
use super::*;
use crate::{AuthSessionStopReport, AuthStopMode};

const CODEX: &str = "codex";
const CLAUDE: &str = "claudeAgent";
const ANTIGRAVITY: &str = "antigravity";
const ANA: &str = "ana@example.com";
const BEA: &str = "bea@example.com";

/// What a check of one instance meets instead of its folder's account.
#[derive(Clone)]
enum Odd {
    Fails,
    Panics,
    Hangs,
}

#[derive(Default)]
struct Driver {
    /// Answers where a sign-in lives; None for a driver with one system store.
    homes: Option<Arc<dyn EngineFactory>>,
    default_home: PathBuf,
    /// Folder -> the account signed in there. An empty name is an account the provider does not name.
    accounts: Mutex<HashMap<PathBuf, String>>,
    /// Instance -> the account its next sign-in ends on.
    next: Mutex<HashMap<String, String>>,
    odd: Mutex<HashMap<String, Odd>>,
    /// Instance -> its checks wait for a permit.
    held: Mutex<HashMap<String, Arc<Semaphore>>>,
    probed: Mutex<Vec<String>>,
    updates: Mutex<HashMap<String, (String, mpsc::UnboundedSender<ProviderAuthState>)>>,
    flows: AtomicUsize,
    starts_signed_in: AtomicBool,
    logouts: Mutex<Vec<String>>,
    logout_fails: AtomicBool,
    /// Sign-outs wait for a permit.
    held_logout: Mutex<Option<Arc<Semaphore>>>,
    cancels: AtomicUsize,
    /// Checks name the account id with the limits, as Codex does.
    names_account_ids: bool,
    /// What a check reads as the used share of the limits; None is the fixed reading.
    used: Mutex<Option<f64>>,
    /// Redemptions as they arrived, and what each answers (then always reset).
    redeemed: Mutex<Vec<(String, goat2_engine_api::ConsumeResetCreditRequest)>>,
    reset_answers: Mutex<Vec<Result<goat2_engine_api::ConsumeResetCreditOutcome, EngineError>>>,
}

fn auth_state(id: &str, phase: ProviderAuthPhase, flow: Option<&str>) -> ProviderAuthState {
    let mut state = idle_auth(id, Vec::new());
    state.phase = phase;
    state.flow_id = flow.map(str::to_owned);
    state
}

impl Driver {
    fn folder(&self, target: &ProviderTarget) -> PathBuf {
        if self.homes.is_none() {
            return self.default_home.clone();
        }
        let own = [&target.shared_home, &target.home];
        own.into_iter()
            .flatten()
            .next()
            .unwrap_or(&self.default_home)
            .clone()
    }
    fn sign_in(&self, target: &ProviderTarget) {
        let id = target.instance_id.as_str();
        if let Some(account) = self.next.lock().unwrap().get(id) {
            let folder = self.folder(target);
            self.accounts
                .lock()
                .unwrap()
                .insert(folder, account.clone());
        }
    }
    fn probes_of(&self, id: &str) -> usize {
        self.probed
            .lock()
            .unwrap()
            .iter()
            .filter(|p| *p == id)
            .count()
    }
    fn hold(&self, id: &str) -> Arc<Semaphore> {
        let gate = Arc::new(Semaphore::new(0));
        self.held
            .lock()
            .unwrap()
            .insert(id.to_owned(), Arc::clone(&gate));
        gate
    }
}

#[async_trait::async_trait]
impl EngineFactory for Driver {
    async fn start(
        &self,
        _spec: goat2_engine_api::SessionSpec,
    ) -> Result<goat2_engine_api::EngineHandle, EngineError> {
        Err(EngineError::Unsupported("start".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        let id = target.instance_id.as_str();
        self.probed.lock().unwrap().push(id.to_owned());
        let held = self.held.lock().unwrap().get(id).cloned();
        if let Some(gate) = held {
            gate.acquire().await.unwrap().forget();
        }
        let odd = self.odd.lock().unwrap().get(id).cloned();
        match odd {
            Some(Odd::Fails) => return Err(EngineError::Unavailable("no answer".into())),
            Some(Odd::Panics) => panic!("the driver's check broke"),
            Some(Odd::Hangs) => std::future::pending::<()>().await,
            None => {}
        }
        let account = self
            .accounts
            .lock()
            .unwrap()
            .get(&self.folder(target))
            .cloned();
        Ok(row(account.as_deref()))
    }
    async fn probe_instance_full(
        &self,
        target: &ProviderTarget,
        _options: &ProbeOptions,
    ) -> Result<goat2_engine_api::ProbeOutcome, EngineError> {
        let probe = self.probe_instance(target).await?;
        let accounts = self.accounts.lock().unwrap();
        let usage = match accounts.get(&self.folder(target)) {
            Some(account) if self.names_account_ids && !account.is_empty() => {
                let id = account
                    .split_once('#')
                    .map_or(account.as_str(), |(_, id)| id);
                let mut usage = serde_json::json!({
                    "providerInstanceId": target.instance_id, "checkedAt": "2026-12-23T00:00:00Z",
                    "windows": [{"id": "five_hour", "kind": "session", "label": "5h", "usedPercent": 10.0, "resetsAt": null}],
                });
                if !id.is_empty() {
                    usage["accountId"] = id.into();
                }
                if let Some(used) = *self.used.lock().unwrap() {
                    let now = goat2_engine_api::now_ms();
                    usage["checkedAt"] = goat2_engine_api::rfc3339_ms(now).into();
                    usage["windows"][0]["usedPercent"] = used.into();
                    usage["resetCredits"] = serde_json::json!({"availableCount": 1});
                }
                ProbeUsageUpdate::Snapshot(serde_json::from_value(usage).unwrap())
            }
            _ => ProbeUsageUpdate::Unchanged,
        };
        Ok(goat2_engine_api::ProbeOutcome { probe, usage })
    }
    async fn auth_start(
        &self,
        target: &ProviderTarget,
        _method: Option<String>,
        updates: mpsc::UnboundedSender<ProviderAuthState>,
    ) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        let flow = format!("flow-{}", self.flows.fetch_add(1, Ordering::SeqCst) + 1);
        if self.starts_signed_in.load(Ordering::SeqCst) {
            self.sign_in(target);
            return Ok(auth_state(id, ProviderAuthPhase::Succeeded, Some(&flow)));
        }
        let waiting = auth_state(id, ProviderAuthPhase::Waiting, Some(&flow));
        self.updates
            .lock()
            .unwrap()
            .insert(id.to_owned(), (flow, updates));
        Ok(waiting)
    }
    /// Signs in and reports it twice, as Claude does: on the flow's updates and as the answer.
    async fn auth_respond(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        _interaction_id: &str,
        _response: ProviderAuthResponse,
    ) -> Result<ProviderAuthState, EngineError> {
        self.sign_in(target);
        let id = target.instance_id.as_str();
        let done = auth_state(id, ProviderAuthPhase::Succeeded, Some(flow_id));
        if let Some((_, updates)) = self.updates.lock().unwrap().remove(id) {
            let _ = updates.send(done.clone());
        }
        Ok(done)
    }
    async fn auth_complete(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
        _callback_url: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.sign_in(target);
        let id = target.instance_id.as_str();
        self.updates.lock().unwrap().remove(id);
        Ok(auth_state(id, ProviderAuthPhase::Succeeded, Some(flow_id)))
    }
    async fn auth_cancel(
        &self,
        target: &ProviderTarget,
        flow_id: &str,
    ) -> Result<ProviderAuthState, EngineError> {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        let id = target.instance_id.as_str();
        match self.updates.lock().unwrap().remove(id) {
            Some(_) => Ok(auth_state(id, ProviderAuthPhase::Cancelled, Some(flow_id))),
            None => Err(EngineError::Unavailable("no such flow".into())),
        }
    }
    async fn auth_logout(&self, target: &ProviderTarget) -> Result<ProviderAuthState, EngineError> {
        let id = target.instance_id.as_str();
        self.logouts.lock().unwrap().push(id.to_owned());
        let held = self.held_logout.lock().unwrap().clone();
        if let Some(gate) = held {
            gate.acquire().await.unwrap().forget();
        }
        if self.logout_fails.load(Ordering::SeqCst) {
            return Ok(auth_state(id, ProviderAuthPhase::Failed, None));
        }
        self.accounts.lock().unwrap().remove(&self.folder(target));
        Ok(auth_state(id, ProviderAuthPhase::Idle, None))
    }
    fn credential_home(&self, target: &ProviderTarget) -> Option<PathBuf> {
        self.homes.as_ref()?.credential_home(target)
    }
    /// A reset that is used frees the limits for the next check.
    async fn consume_reset_credit(
        &self,
        target: &ProviderTarget,
        req: goat2_engine_api::ConsumeResetCreditRequest,
    ) -> Result<goat2_engine_api::ConsumeResetCreditOutcome, EngineError> {
        use goat2_engine_api::ConsumeResetCreditOutcome::{AlreadyRedeemed, Reset};
        let id = target.instance_id.to_string();
        self.redeemed.lock().unwrap().push((id, req));
        let mut answers = self.reset_answers.lock().unwrap();
        let answer = if answers.is_empty() {
            Ok(Reset)
        } else {
            answers.remove(0)
        };
        if matches!(answer, Ok(Reset | AlreadyRedeemed)) {
            *self.used.lock().unwrap() = Some(0.0);
        }
        answer
    }
}

/// account is an email, or email#id for one of several accounts of that email (an empty id is one not named).
fn row(account: Option<&str>) -> ProviderProbeResult {
    let account = account.map(|a| a.split_once('#').map_or(a, |(email, _)| email));
    let auth = match account {
        None => serde_json::json!({"status": "unauthenticated"}),
        Some("") => serde_json::json!({"status": "authenticated"}),
        Some(email) => serde_json::json!({"status": "authenticated", "email": email}),
    };
    serde_json::from_value(serde_json::json!({
        "installed": true, "status": "ready", "checkedAt": "2026-12-23T00:00:00Z", "auth": auth, "models": [],
    }))
    .unwrap()
}

#[path = "reset_credit_tests.rs"]
mod reset_credit_tests;

#[derive(Clone)]
struct TestHost {
    providers: Arc<Providers>,
    store: Arc<dyn ThreadStore>,
    stopped: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl ProvidersHost for TestHost {
    fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
    fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
        false
    }
    fn signin_links(&self) -> Vec<crate::SigninLink> {
        Vec::new()
    }
    fn store(&self) -> &Arc<dyn ThreadStore> {
        &self.store
    }
    fn providers(&self) -> &Providers {
        &self.providers
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    fn plan_mode_enabled(&self) -> bool {
        false
    }
    async fn host_skills(
        &self,
        _driver: &str,
        _cwd: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        Vec::new()
    }
    async fn auth_transition_sessions(
        &self,
        instance_id: &str,
        mode: AuthStopMode,
    ) -> AuthSessionStopReport {
        if mode == AuthStopMode::Hold {
            self.stopped.lock().unwrap().push(instance_id.to_owned());
        }
        AuthSessionStopReport::default()
    }
    fn clone_host(&self) -> Arc<dyn ProvidersHost> {
        Arc::new(self.clone())
    }
}

struct Fixture {
    host: TestHost,
    driver: Arc<Driver>,
    settings: Arc<SettingsStore>,
    name: &'static str,
    dir: tempfile::TempDir,
}

/// The accounts of one provider: its default entry (signed out), personal (named Personal) and work.
fn fixture(name: &'static str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let default_home = dir.path().join("default-home");
    std::fs::create_dir(&default_home).unwrap();
    let homes: Option<Arc<dyn EngineFactory>> = match name {
        CODEX => Some(Arc::new(goat2_engine_codex::CodexEngineFactory::new(
            goat2_engine_codex::CodexEngineOptions {
                env_set: vec![("CODEX_HOME".into(), default_home.clone().into_os_string())],
                ..Default::default()
            },
        ))),
        CLAUDE => {
            let mut options = goat2_engine_claude::ClaudeEngineOptions::default();
            options.launch.env.push((
                "CLAUDE_CONFIG_DIR".into(),
                default_home.to_string_lossy().into_owned(),
            ));
            Some(Arc::new(goat2_engine_claude::ClaudeEngineFactory::new(
                options,
            )))
        }
        _ => None,
    };
    let driver = Arc::new(Driver {
        homes,
        default_home,
        names_account_ids: name == CODEX,
        ..Driver::default()
    });
    let factories: BTreeMap<String, Arc<dyn EngineFactory>> =
        [(name.to_owned(), driver.clone() as Arc<dyn EngineFactory>)].into();
    let providers = Arc::new(Providers::open(dir.path(), factories));
    let settings = Arc::new(SettingsStore::open(dir.path()));
    providers.attach_settings_store(Arc::clone(&settings));
    {
        let mut state = providers.state.lock().unwrap();
        for id in ["personal", "work"] {
            let mut instance = ProviderInstance::default_slot(name);
            instance.instance_id = id.to_owned();
            instance.auto_enabled = Some(false);
            state.instances.push(instance);
        }
        state.instances[1].display_name = Some("Personal".into());
    }
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    Fixture {
        host: TestHost {
            providers,
            store: Arc::new(store),
            stopped: Arc::default(),
        },
        driver,
        settings,
        name,
        dir,
    }
}

async fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
    let until = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(tokio::time::Instant::now() < until, "never: {what}"); // discipline-allow: test-wall-clock bounded wait for a state, no child process
        tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep polling step of that bounded wait
    }
}

/// A call that must not wait for a check.
async fn at_once<T>(call: impl std::future::Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), call)
        .await
        .expect("the command waited for the check")
}

impl Fixture {
    fn providers(&self) -> &Providers {
        &self.host.providers
    }
    fn instance(&self, id: &str, change: impl FnOnce(&mut ProviderInstance)) {
        let mut state = self.providers().state.lock().unwrap();
        change(
            state
                .instances
                .iter_mut()
                .find(|i| i.instance_id == id)
                .unwrap(),
        );
    }
    fn target(&self, id: &str) -> ProviderTarget {
        let instance = self.providers().instance(id).unwrap();
        self.providers().target_of(&instance).unwrap()
    }
    /// id is signed in to account, and its row says so.
    async fn signed_in(&self, id: &str, account: &str) {
        let folder = self.driver.folder(&self.target(id));
        self.driver
            .accounts
            .lock()
            .unwrap()
            .insert(folder, account.to_owned());
        self.refresh(id).await;
    }
    async fn refresh(&self, id: &str) {
        self.providers()
            .refresh(&self.host, Some(id))
            .await
            .unwrap();
    }
    /// The account in id's folder.
    fn account(&self, id: &str) -> Option<String> {
        let folder = self.driver.folder(&self.target(id));
        self.driver.accounts.lock().unwrap().get(&folder).cloned()
    }
    fn next(&self, id: &str, account: &str) {
        self.driver
            .next
            .lock()
            .unwrap()
            .insert(id.to_owned(), account.to_owned());
    }
    fn flow(&self, id: &str) -> ProviderAuthState {
        self.providers()
            .state
            .lock()
            .unwrap()
            .auth
            .get(id)
            .cloned()
            .unwrap()
    }
    fn row(&self, id: &str) -> Option<ServerProviderAuth> {
        let state = self.providers().state.lock().unwrap();
        state.probes.get(id).map(|probe| probe.auth.clone())
    }
    fn logouts(&self) -> Vec<String> {
        self.driver.logouts.lock().unwrap().clone()
    }
    async fn start(&self, id: &str) -> ProviderAuthState {
        let started = self.providers().auth_start(&self.host, id, None);
        at_once(started).await.unwrap().0
    }
    async fn respond(&self, id: &str, flow: &str) -> Result<ProviderAuthState, ProviderRefusal> {
        let response = ProviderAuthResponse::Credentials {
            values: BTreeMap::new(),
        };
        at_once(
            self.providers()
                .auth_respond(&self.host, id, flow, "key", response),
        )
        .await
    }
    /// The browser half of a sign-in ends: the account is saved, then the driver reports it.
    fn finish(&self, id: &str) {
        self.driver.sign_in(&self.target(id));
        let (flow, updates) = self.driver.updates.lock().unwrap().remove(id).unwrap();
        updates
            .send(auth_state(id, ProviderAuthPhase::Succeeded, Some(&flow)))
            .unwrap();
    }
    async fn ended(&self, id: &str) -> ProviderAuthState {
        eventually("the sign-in ends", || auth_terminal(&self.flow(id).phase)).await;
        self.flow(id)
    }
    /// A whole browser sign-in of id that ends on account.
    async fn sign_in(&self, id: &str, account: &str) -> ProviderAuthState {
        self.next(id, account);
        self.start(id).await;
        self.finish(id);
        self.ended(id).await
    }
    fn default_account(&self) -> Option<String> {
        self.settings
            .get()
            .driver_default_accounts
            .get(self.name)
            .cloned()
    }
}

#[track_caller]
fn assert_refused(state: &ProviderAuthState, sibling: &str) {
    assert_eq!(state.phase, ProviderAuthPhase::Failed, "{state:?}");
    let failure = state.failure.as_ref().expect("a reason");
    assert_eq!(failure.reason, ProviderAuthFailureReason::DuplicateAccount);
    assert_eq!(failure.instance_id.as_str(), sibling);
}

#[tokio::test]
async fn every_way_to_finish_a_sign_in_refuses_an_account_a_sibling_uses() {
    for way in ["start", "respond", "complete", "watch"] {
        let f = fixture(CODEX);
        f.signed_in("personal", ANA).await;
        f.next("work", ANA);
        f.driver
            .starts_signed_in
            .store(way == "start", Ordering::SeqCst);
        let started = f.start("work").await;
        let flow = started.flow_id.clone().unwrap();
        let answer = match way {
            "respond" => Some(f.respond("work", &flow).await.unwrap()),
            "complete" => {
                let url = "http://localhost:1/callback";
                let done = f.providers().auth_complete(&f.host, "work", &flow, url);
                Some(at_once(done).await.unwrap())
            }
            "start" => Some(started),
            _ => {
                f.finish("work");
                None
            }
        };
        if let Some(answer) = answer {
            assert_ne!(answer.phase, ProviderAuthPhase::Succeeded, "{way}");
        }
        let end = f.ended("work").await;
        assert_refused(&end, "personal");
        assert_eq!(end.flow_id.as_deref(), Some(flow.as_str()), "{way}");
        assert_eq!(end.failure.unwrap().alias.as_deref(), Some("Personal"));
        assert!(end.message.unwrap().contains("Personal"), "{way}");
        // Each Codex account has a private home, so only the new one is signed out.
        assert_eq!(f.logouts(), ["work"], "{way}");
        assert_eq!(f.account("work"), None, "{way}");
        assert_eq!(f.account("personal").as_deref(), Some(ANA), "{way}");
        assert_eq!(*f.host.stopped.lock().unwrap(), ["work"], "{way}");
    }
}

#[tokio::test]
async fn a_sign_in_that_cannot_be_a_second_entry_succeeds() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    let end = f.sign_in("work", BEA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "another account");
    assert_eq!(end.failure, None);
    // An account the provider does not name, and one whose check fails, cannot be compared.
    let end = f.sign_in("work", "").await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "no identity");
    let odd = |odd| f.driver.odd.lock().unwrap().insert("work".into(), odd);
    odd(Odd::Fails);
    let end = f.sign_in("work", ANA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "a failed check");
    // The provider's default entry may repeat an account.
    let end = f.sign_in(CODEX, ANA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "the default entry");
    assert!(f.logouts().is_empty());
}

#[tokio::test]
async fn codex_accounts_of_one_email_are_told_apart_by_their_account_id() {
    let f = fixture(CODEX);
    f.signed_in("personal", "ana@example.com#own").await;
    let end = f.sign_in("work", "ana@example.com#team").await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "{end:?}");
    assert_eq!(f.account("work").as_deref(), Some("ana@example.com#team"));
    assert_eq!(f.logouts(), Vec::<String>::new());
    let end = f.sign_in("work", "ana@example.com#own").await;
    assert_refused(&end, "personal");
}

#[tokio::test]
async fn a_codex_sign_in_without_an_account_id_is_never_refused_on_a_guess() {
    let f = fixture(CODEX);
    f.signed_in("personal", "ana@example.com#own").await;
    let end = f.sign_in("work", "ana@example.com#").await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded, "{end:?}");
    assert_eq!(f.logouts(), Vec::<String>::new());
}

#[tokio::test]
async fn a_signed_in_codex_sibling_is_asked_for_an_account_id_the_host_lacks() {
    let f = fixture(CODEX);
    f.signed_in("personal", "ana@example.com#own").await;
    f.providers().state.lock().unwrap().usage.clear();
    let before = f.driver.probes_of("personal");
    let end = f.sign_in("work", "ana@example.com#own").await;
    assert_refused(&end, "personal");
    assert_eq!(f.driver.probes_of("personal"), before + 1);
    assert_eq!(
        f.account("personal").as_deref(),
        Some("ana@example.com#own")
    );
}

#[tokio::test]
async fn a_slow_check_holds_up_no_other_command() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let flow = f.start("work").await.flow_id.unwrap();
    let gate = f.driver.hold("work");
    // What the driver queued before its answer arrives late and changes nothing.
    let updates = f.driver.updates.lock().unwrap()["work"].1.clone();
    let answer = f.respond("work", &flow).await.unwrap();
    assert_eq!(answer.phase, ProviderAuthPhase::Verifying);
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    let late = auth_state("work", ProviderAuthPhase::Waiting, Some(&flow));
    updates.send(late).unwrap();
    assert_eq!(f.flow("work").phase, ProviderAuthPhase::Verifying);
    // Commands on a sibling and on the same account both answer while the check runs.
    let other = f.start("personal").await;
    assert_eq!(other.phase, ProviderAuthPhase::Waiting);
    assert_eq!(f.start("work").await.flow_id, Some(flow.clone()));
    assert!(f.respond("work", &flow).await.is_err(), "answered already");
    for _ in 0..50 {
        tokio::task::yield_now().await;
        assert_eq!(f.flow("work").phase, ProviderAuthPhase::Verifying);
    }
    gate.add_permits(100);
    assert_refused(&f.ended("work").await, "personal");
}

#[tokio::test]
async fn a_slow_sign_out_of_a_refused_entry_holds_up_no_other_command() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let gate = Arc::new(Semaphore::new(0));
    *f.driver.held_logout.lock().unwrap() = Some(Arc::clone(&gate));
    let flow = f.start("work").await.flow_id.unwrap();
    f.respond("work", &flow).await.unwrap();
    eventually("the sign-out began", || f.logouts() == ["work"]).await;
    // Too late to cancel: the answer is the flow as it stands, and the refusal still comes.
    let cancel = at_once(f.providers().auth_cancel(&f.host, "work", &flow)).await;
    assert_eq!(cancel.unwrap().phase, ProviderAuthPhase::Verifying);
    assert_eq!(f.start("work").await.flow_id, Some(flow.clone()));
    assert!(f.respond("work", &flow).await.is_err());
    assert_eq!(f.start("personal").await.phase, ProviderAuthPhase::Waiting);
    gate.add_permits(1);
    assert_refused(&f.ended("work").await, "personal");
}

#[tokio::test]
async fn a_home_changed_during_a_check_is_read_again() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let flow = f.start("work").await.flow_id.unwrap();
    let gate = f.driver.hold("work");
    f.respond("work", &flow).await.unwrap();
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    // The entry moves to a folder that holds another account while the old one is being read.
    let moved = f.dir.path().join("moved-home");
    std::fs::create_dir(&moved).unwrap();
    let account = (moved.clone(), BEA.to_owned());
    f.driver.accounts.lock().unwrap().extend([account]);
    let patch = goat2_contracts::ProviderConfigPatch(
        [(
            settings::SHADOW_HOME_PATH.to_owned(),
            Some(moved.to_string_lossy().into_owned()),
        )]
        .into(),
    );
    let work = f.providers().instance("work").unwrap();
    f.providers()
        .set_instance(&f.host, work, &patch, &[])
        .unwrap();
    gate.add_permits(100);
    assert_eq!(f.ended("work").await.phase, ProviderAuthPhase::Succeeded);
    assert!(f.logouts().is_empty());
}

#[tokio::test]
async fn a_check_outlives_the_caller_that_began_it() {
    let f = Arc::new(fixture(CODEX));
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let gate = f.driver.hold("work");
    f.driver.starts_signed_in.store(true, Ordering::SeqCst);
    let caller = tokio::spawn({
        let f = Arc::clone(&f);
        async move {
            f.start("work").await;
            std::future::pending::<()>().await;
        }
    });
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    assert_eq!(f.flow("work").phase, ProviderAuthPhase::Verifying);
    gate.add_permits(100);
    assert_refused(&f.ended("work").await, "personal");
    assert_eq!(f.logouts(), ["work"]);
}

#[tokio::test]
async fn a_cancelled_check_keeps_the_login_and_never_touches_the_next_sign_in() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let first = f.start("work").await.flow_id.unwrap();
    let gate = f.driver.hold("work");
    f.respond("work", &first).await.unwrap();
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    let cancelled = at_once(f.providers().auth_cancel(&f.host, "work", &first)).await;
    assert_eq!(cancelled.unwrap().phase, ProviderAuthPhase::Cancelled);
    assert_eq!(f.driver.cancels.load(Ordering::SeqCst), 0, "its flow ended");
    // The next sign-in starts while the old check would still wait.
    let second = f.start("work").await.flow_id.unwrap();
    assert_ne!(first, second);
    gate.add_permits(100);
    eventually("the row is checked again", || {
        f.row("work").is_some_and(|auth| auth.email.is_some())
    })
    .await;
    assert_eq!(f.flow("work").flow_id, Some(second.clone()));
    assert_eq!(f.flow("work").phase, ProviderAuthPhase::Waiting);
    assert_eq!(f.account("work").as_deref(), Some(ANA), "the login stays");
    assert!(f.logouts().is_empty());
    {
        let state = f.providers().state.lock().unwrap();
        let mut instances = state.instances.iter();
        let instance = instances.find(|i| i.instance_id == "work").unwrap();
        let auth = &state.probes["work"].auth;
        let health = f
            .providers()
            .listed_health(&state, &f.settings.get(), instance, auth)
            .unwrap();
        assert_eq!(
            health.duplicate_of_instance_id.unwrap().as_str(),
            "personal"
        );
    }
    f.finish("work");
    assert_refused(&f.ended("work").await, "personal");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_sign_ins_that_end_together_one_is_kept() {
    for round in 0..25 {
        let f = fixture(CODEX);
        for id in ["personal", "work"] {
            f.next(id, ANA);
            // Never checked: each could find the other only by asking the driver.
            f.providers().state.lock().unwrap().probes.remove(id);
        }
        f.start("personal").await;
        f.start("work").await;
        let gates = ["personal", "work"].map(|id| f.driver.hold(id));
        f.finish("personal");
        f.finish("work");
        for id in ["personal", "work"] {
            eventually("both checks began", || f.driver.probes_of(id) >= 1).await;
        }
        for gate in &gates {
            gate.add_permits(100);
        }
        let ends = [f.ended("personal").await, f.ended("work").await];
        let (kept, refused) = match ends[0].phase {
            ProviderAuthPhase::Succeeded => ("personal", "work"),
            _ => ("work", "personal"),
        };
        assert_eq!(
            f.flow(kept).phase,
            ProviderAuthPhase::Succeeded,
            "round {round}"
        );
        assert_refused(&f.flow(refused), kept);
        assert_eq!(f.account(kept).as_deref(), Some(ANA), "round {round}");
        assert_eq!(f.logouts(), [refused], "round {round}");
    }
}

/// Antigravity signs nobody out, so refusing the first on the second's word would end with both refused.
#[tokio::test]
async fn a_sibling_whose_own_check_began_meanwhile_does_not_refuse_the_first() {
    let f = fixture(ANTIGRAVITY);
    // The default entry reads the same store: known as signed out, so it is not the one asked.
    f.refresh(ANTIGRAVITY).await;
    f.next("personal", ANA);
    f.next("work", ANA);
    f.start("personal").await;
    f.start("work").await;
    let gate = f.driver.hold("personal");
    f.finish("work");
    eventually("work's check asked personal", || {
        f.driver.probes_of("personal") == 1
    })
    .await;
    f.finish("personal");
    eventually("personal's own check began", || {
        f.driver.probes_of("personal") == 2
    })
    .await;
    // Only the question of work's check is answered.
    gate.add_permits(1);
    assert_eq!(f.ended("work").await.phase, ProviderAuthPhase::Succeeded);
    gate.add_permits(100);
    assert_refused(&f.ended("personal").await, "work");
}

#[tokio::test]
async fn a_sibling_without_a_usable_row_is_asked_once() {
    for sibling in ["off", "unchecked", "timed out"] {
        let f = fixture(CODEX);
        f.signed_in("personal", ANA).await;
        match sibling {
            "off" => {
                f.instance("personal", |i| i.enabled = false);
                f.refresh("personal").await;
            }
            "unchecked" => {
                let mut state = f.providers().state.lock().unwrap();
                state.probes.remove("personal");
            }
            _ => {
                let marker = status_only(ServerProviderState::Warning, CHECK_TIMED_OUT);
                let mut state = f.providers().state.lock().unwrap();
                state.probes.insert("personal".into(), marker);
            }
        }
        let before = f.driver.probes_of("personal");
        assert_refused(&f.sign_in("work", ANA).await, "personal");
        assert_eq!(f.driver.probes_of("personal"), before + 1, "{sibling}");
        assert_eq!(f.account("personal").as_deref(), Some(ANA), "{sibling}");
    }
}

#[tokio::test]
async fn a_sibling_that_never_answers_does_not_stop_a_sign_in() {
    let f = fixture(CODEX);
    let hangs = Odd::Hangs;
    f.driver
        .odd
        .lock()
        .unwrap()
        .insert("personal".into(), hangs);
    let end = f.sign_in("work", ANA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded);
    assert!(f.logouts().is_empty());
}

#[tokio::test]
async fn a_default_entry_that_signs_in_during_a_check_is_compared_too() {
    let f = fixture(CODEX);
    // Known as signed out when work's check looks around.
    f.refresh(CODEX).await;
    f.next("work", ANA);
    f.start("work").await;
    let personal = f.driver.hold("personal");
    f.finish("work");
    eventually("work's check asked personal", || {
        f.driver.probes_of("personal") == 1
    })
    .await;
    // The default entry is never checked itself, and its row does not say yet who signed in.
    let default = f.driver.hold(CODEX);
    let end = f.sign_in(CODEX, ANA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded);
    eventually("the default entry's row is being read", || {
        f.driver.probes_of(CODEX) == 2
    })
    .await;
    personal.add_permits(100);
    eventually("work's check asked the default entry or ended", || {
        f.driver.probes_of(CODEX) == 3 || auth_terminal(&f.flow("work").phase)
    })
    .await;
    default.add_permits(100);
    assert_refused(&f.ended("work").await, CODEX);
    assert_eq!(f.logouts(), ["work"]);
    assert_eq!(f.account(CODEX).as_deref(), Some(ANA));
}

#[tokio::test]
async fn an_account_just_accepted_is_known_before_its_row_is() {
    let f = fixture(CODEX);
    f.next("personal", ANA);
    f.start("personal").await;
    let gate = f.driver.hold("personal");
    f.finish("personal");
    gate.add_permits(1);
    assert_eq!(
        f.ended("personal").await.phase,
        ProviderAuthPhase::Succeeded
    );
    // Its row is still being checked, and stays so.
    eventually("the row's check began", || {
        f.driver.probes_of("personal") == 2
    })
    .await;
    assert_refused(&f.sign_in("work", ANA).await, "personal");
    assert_eq!(f.driver.probes_of("personal"), 2, "not asked again");
}

#[tokio::test]
async fn an_account_signed_out_elsewhere_does_not_get_its_name_back_when_a_check_fails() {
    let f = fixture(CODEX);
    let name = || {
        let state = f.providers().state.lock().unwrap();
        let rows = f.providers().entries(&f.host, &state, &[]);
        let row = rows.iter().find(|row| row.instance_id.as_str() == "work");
        row.unwrap().account_name.clone()
    };
    // Only one of several accounts is named after its sign-in.
    f.signed_in("personal", BEA).await;
    f.next("work", ANA);
    f.start("work").await;
    // The check of the account is let through, the one of the row after it is held.
    let gate = f.driver.hold("work");
    f.finish("work");
    gate.add_permits(1);
    assert_eq!(f.ended("work").await.phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        name().as_deref(),
        Some("a•••@example.com"),
        "named the moment the sign-in succeeded"
    );
    // Signed out by another program before the row was ever read.
    let folder = f.driver.folder(&f.target("work"));
    f.driver.accounts.lock().unwrap().remove(&folder);
    gate.add_permits(100);
    eventually("the row says signed out", || {
        f.row("work")
            .is_some_and(|auth| auth.status == ServerProviderAuthStatus::Unauthenticated)
    })
    .await;
    assert_eq!(name(), None);
    let fails = Odd::Fails;
    f.driver.odd.lock().unwrap().insert("work".into(), fails);
    f.refresh("work").await;
    assert_eq!(name(), None, "nobody is signed in");
}

#[tokio::test]
async fn claude_accounts_that_share_a_folder_are_never_signed_out() {
    for linked in [false, true] {
        if linked && !cfg!(unix) {
            continue;
        }
        let f = fixture(CLAUDE);
        let shared = f.dir.path().join("shared-home");
        std::fs::create_dir(&shared).unwrap();
        #[cfg(unix)]
        let second = if linked {
            let link = f.dir.path().join("same-home-by-a-link");
            std::os::unix::fs::symlink(&shared, &link).unwrap();
            link
        } else {
            shared.clone()
        };
        #[cfg(not(unix))]
        let second = shared.clone();
        for (id, home) in [("personal", &shared), ("work", &second)] {
            let home = home.to_string_lossy().into_owned();
            f.instance(id, |i| {
                i.config.insert(settings::HOME_PATH.into(), home);
            });
        }
        f.signed_in("personal", ANA).await;
        let saved = f.driver.accounts.lock().unwrap().clone();
        let end = f.sign_in("work", ANA).await;
        assert_refused(&end, "personal");
        assert!(end.message.unwrap().contains("not signed out"));
        assert!(f.logouts().is_empty(), "linked: {linked}");
        for (folder, account) in saved {
            let accounts = f.driver.accounts.lock().unwrap();
            assert_eq!(accounts.get(&folder), Some(&account));
        }
    }
}

#[tokio::test]
async fn claude_accounts_with_their_own_folders_lose_only_the_second_sign_in() {
    let f = fixture(CLAUDE);
    f.signed_in("personal", ANA).await;
    assert_refused(&f.sign_in("work", ANA).await, "personal");
    assert_eq!(f.logouts(), ["work"]);
    assert_eq!(f.account("personal").as_deref(), Some(ANA));
}

#[tokio::test]
async fn antigravity_is_refused_without_a_sign_out() {
    let f = fixture(ANTIGRAVITY);
    f.signed_in("personal", ANA).await;
    let flow = {
        f.next("work", ANA);
        f.start("work").await.flow_id.unwrap()
    };
    let gate = f.driver.hold("work");
    f.respond("work", &flow).await.unwrap();
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    assert!(
        f.providers().is_auth_transition_active("work"),
        "no session starts on an account that is being checked"
    );
    gate.add_permits(100);
    let end = f.ended("work").await;
    assert_refused(&end, "personal");
    assert!(end.message.unwrap().contains("not signed out"));
    assert!(f.logouts().is_empty());
    assert_eq!(f.account("personal").as_deref(), Some(ANA));
    eventually("sessions may start again", || {
        !f.providers().is_auth_transition_active("work")
    })
    .await;
}

#[tokio::test]
async fn a_sign_out_that_fails_is_said_and_moves_no_default() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    let default = |s: &mut goat2_contracts::HostSettings| {
        s.driver_default_accounts
            .insert(CODEX.into(), "work".into());
    };
    f.settings.update(default).unwrap();
    f.driver.logout_fails.store(true, Ordering::SeqCst);
    let end = f.sign_in("work", ANA).await;
    assert_refused(&end, "personal");
    assert!(end.message.unwrap().contains("could not sign"));
    assert_eq!(f.logouts(), ["work"]);
    assert_eq!(f.default_account().as_deref(), Some("work"));
    // A person's own sign-out reads the driver's answer the same way.
    let state = f.providers().auth_logout(&f.host, "work").await.unwrap();
    assert_eq!(state.phase, ProviderAuthPhase::Failed);
    assert_eq!(f.default_account().as_deref(), Some("work"));
}

#[tokio::test]
async fn a_refused_default_gives_its_place_and_its_saved_key_up() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    let default = |s: &mut goat2_contracts::HostSettings| {
        s.driver_default_accounts
            .insert(CODEX.into(), "work".into());
    };
    f.settings.update(default).unwrap();
    // A value this sign-in saved is the entry's own, not a sign of another account's token.
    let saved = [(
        "OPENAI_API_KEY".to_owned(),
        "sk-saved-by-sign-in".to_owned(),
    )];
    f.providers()
        .store_sign_in_environment(&f.host, "work", saved.into())
        .unwrap();
    assert_refused(&f.sign_in("work", ANA).await, "personal");
    assert_eq!(f.logouts(), ["work"]);
    assert_eq!(f.default_account().as_deref(), Some("personal"));
    let work = f.providers().instance("work").unwrap();
    assert!(work.environment.is_empty() && work.sign_in_environment.is_empty());
}

#[tokio::test]
async fn a_sign_out_hands_the_default_to_no_entry_that_lost_its_sign_in_with_it() {
    for (shared, next) in [(true, None), (false, Some("work"))] {
        let f = fixture(CLAUDE);
        if shared {
            let home = f.dir.path().join("shared-home");
            std::fs::create_dir(&home).unwrap();
            for id in ["personal", "work"] {
                f.instance(id, |i| {
                    let home = home.to_string_lossy().into_owned();
                    i.config.insert("homePath".into(), home);
                });
            }
        }
        f.signed_in("personal", ANA).await;
        f.signed_in("work", if shared { ANA } else { BEA }).await;
        f.settings
            .update(|s| {
                s.driver_default_accounts
                    .insert(CLAUDE.into(), "personal".into());
            })
            .unwrap();
        let signed_out = f.providers().auth_logout(&f.host, "personal");
        signed_out.await.unwrap();
        assert_eq!(f.default_account().as_deref(), next, "shared: {shared}");
    }
}

#[tokio::test]
async fn a_removed_account_takes_its_settings_with_it() {
    let f = fixture(CODEX);
    f.settings
        .update(|s| {
            s.driver_default_accounts
                .insert(CODEX.into(), "work".into());
            s.provider_account_order
                .insert(CODEX.into(), vec!["work".into(), "personal".into()]);
            s.paused_accounts.insert(CODEX.into(), vec!["work".into()]);
            s.paused_accounts.insert(CLAUDE.into(), vec!["work".into()]);
        })
        .unwrap();
    f.signed_in("work", ANA).await;
    let kind = || f.providers().state.lock().unwrap().health.kind("work");
    assert!(kind().is_some());
    f.providers().delete_instance(&f.host, "work").unwrap();
    assert_eq!(kind(), None, "a later account with this id is another one");
    let s = f.settings.get();
    assert_eq!(s.driver_default_accounts.get(CODEX), None);
    assert_eq!(s.provider_account_order[CODEX], ["personal"]);
    assert_eq!(s.paused_accounts.get(CODEX), None);
    assert_eq!(s.paused_accounts[CLAUDE], ["work"], "another provider's");
}

#[tokio::test]
async fn only_a_check_shows_that_a_codex_quota_is_over_early() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    let now = goat2_engine_api::now_ms();
    let signal =
        goat2_engine_api::AccountSignal::from_error(None, &["usageLimitExceeded"], None, now);
    let verdict = account_health::classify(CODEX, None, &signal.unwrap(), now).unwrap();
    let epoch = {
        let mut state = f.providers().state.lock().unwrap();
        state.health.record(CODEX, "personal", verdict, now);
        epoch_of(&state, "personal")
    };
    let own = f.providers().instance("personal").unwrap();
    let auth = f.row("personal").unwrap();
    let open = || {
        let state = f.providers().state.lock().unwrap();
        let settings = f.settings.get();
        let health = f
            .providers()
            .health_in(&state, &settings, &own, &auth, None);
        health.status == goat2_contracts::AccountHealthStatus::Open
    };
    assert!(!open());
    let left: goat2_contracts::ProviderUsageSnapshot = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "personal", "accountId": ANA,
        "checkedAt": goat2_engine_api::rfc3339_ms(now + 1_000),
        "windows": [{"id": "primary", "kind": "session", "label": "5h", "usedPercent": 10.0}],
    }))
    .unwrap();
    let session = UsageProducer::new("idle".into(), 0);
    let id = ProviderInstanceId::new("personal");
    f.providers()
        .record_usage(&f.host, Some(&id), epoch, session, left.clone());
    assert!(!open(), "an idle session can repeat what it saw before");
    f.providers().record_probe_usage(&f.host, epoch, left);
    assert!(open());
}

#[tokio::test]
async fn a_token_the_person_set_makes_the_sign_in_not_provably_its_own() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.instance("work", |i| i.environment = vec!["OPENAI_API_KEY".into()]);
    let key = [("OPENAI_API_KEY".to_owned(), "sk-set-by-hand".to_owned())];
    f.providers()
        .state
        .lock()
        .unwrap()
        .secrets
        .insert("work".into(), key.into());
    assert_refused(&f.sign_in("work", ANA).await, "personal");
    assert!(f.logouts().is_empty());
    assert_eq!(f.account("work").as_deref(), Some(ANA));
}

#[tokio::test]
async fn a_check_that_breaks_fails_the_sign_in_and_blocks_nothing() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    let panics = Odd::Panics;
    f.driver.odd.lock().unwrap().insert("work".into(), panics);
    let end = f.sign_in("work", BEA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Failed);
    assert_eq!(end.failure, None);
    f.driver.odd.lock().unwrap().clear();
    let end = f.sign_in("work", BEA).await;
    assert_eq!(end.phase, ProviderAuthPhase::Succeeded);
}

#[tokio::test]
async fn a_sign_out_during_a_check_wins() {
    let f = fixture(CODEX);
    f.signed_in("personal", ANA).await;
    f.next("work", ANA);
    let flow = f.start("work").await.flow_id.unwrap();
    let gate = f.driver.hold("work");
    f.respond("work", &flow).await.unwrap();
    eventually("the check began", || f.driver.probes_of("work") == 1).await;
    let out = at_once(f.providers().auth_logout(&f.host, "work"));
    assert_eq!(out.await.unwrap().phase, ProviderAuthPhase::Idle);
    gate.add_permits(100);
    // The next sign-in begins only once the old check is gone, so its end is seen here.
    let next = f.start("work").await;
    assert_eq!(next.phase, ProviderAuthPhase::Waiting);
    assert_eq!(f.flow("work").flow_id, next.flow_id);
    assert_eq!(f.logouts(), ["work"], "signed out once");
}

#[cfg(unix)]
#[path = "install_admission_tests.rs"]
mod install_admission;

/// Both are shown as b•••@gmail.com.
const KYC02: &str = "bitkyc02@gmail.com";
const KYC09: &str = "bitkyc09@gmail.com";

fn matched(id: &str) -> AccountMatchOutcome {
    AccountMatchOutcome::Matched {
        instance_id: id.into(),
    }
}

fn mismatch(id: &str) -> AccountMatchOutcome {
    AccountMatchOutcome::Mismatch {
        instance_id: Some(id.into()),
    }
}

fn unconfirmed(id: &str, reason: UnconfirmedReason) -> AccountMatchOutcome {
    AccountMatchOutcome::IdentityUnconfirmed {
        instance_id: id.into(),
        reason,
    }
}

fn already(id: &str) -> AccountMatchOutcome {
    AccountMatchOutcome::AlreadySatisfied {
        instance_id: id.into(),
    }
}

impl Fixture {
    /// Makes id the default if it is signed in to account (an email, or email#id); else how it compares.
    fn switch(&self, id: &str, account: &str) -> Result<(), AccountMatchOutcome> {
        let (email, account_id) = account.split_once('#').unzip();
        let expected = AccountExpectation::new(email.unwrap_or(account), account_id).unwrap();
        let before = self.settings.get();
        let done = self
            .providers()
            .set_default_expecting(&self.host, self.name, id, &expected);
        match done {
            Ok(accounts) => {
                assert_eq!(accounts.default_instance_id.unwrap().as_str(), id);
                Ok(())
            }
            Err(DefaultRefusal::Identity(outcome)) => {
                assert_eq!(self.settings.get(), before, "a refusal stores nothing");
                Err(outcome)
            }
            Err(DefaultRefusal::Edit(why)) => panic!("{why:?}"),
        }
    }
    fn find(&self, email: &str) -> AccountMatchOutcome {
        let expected = AccountExpectation::new(email, None).unwrap();
        let selector = goat2_contracts::AccountSelector::driver(self.name);
        self.providers().find_expected_account(&selector, &expected)
    }
    fn outcome(&self, email: &str, ended: &ProviderAuthState) -> AccountMatchOutcome {
        let expected = AccountExpectation::new(email, None).unwrap();
        self.providers().sign_in_outcome(&expected, ended)
    }
}

#[tokio::test]
async fn the_default_moves_only_to_an_entry_confirmed_as_the_expected_account() {
    let f = fixture(CLAUDE);
    f.signed_in("personal", KYC02).await;
    f.signed_in("work", KYC09).await;
    assert_eq!(f.switch("work", KYC02), Err(mismatch("work")));
    assert_eq!(f.default_account(), None);
    assert_eq!(f.switch("work", " BitKyc09@Gmail.com"), Ok(()));
    assert_eq!(f.default_account().as_deref(), Some("work"));

    // The provider stops naming the account, then the row is gone: neither says who it is.
    f.signed_in("personal", "").await;
    let nameless = unconfirmed("personal", UnconfirmedReason::NoAddress);
    assert_eq!(f.switch("personal", KYC02), Err(nameless));
    f.providers()
        .state
        .lock()
        .unwrap()
        .probes
        .remove("personal");
    let unchecked = unconfirmed("personal", UnconfirmedReason::NotChecked);
    assert_eq!(f.switch("personal", KYC02), Err(unchecked));
    assert_eq!(f.default_account().as_deref(), Some("work"));
}

/// The same check behind the edit that settings, commands and linked machines send.
#[tokio::test]
async fn an_edit_that_names_the_account_stores_nothing_for_another_one() {
    let f = fixture(CLAUDE);
    f.signed_in("work", KYC09).await;
    let edit = |email: &str| ProviderAccountEdit::SetDefault {
        instance_id: "work".into(),
        expected: Some(goat2_contracts::ExpectedAccount {
            email: email.into(),
            account_id: None,
        }),
    };
    let send = |email: &str| f.providers().edit_account(&f.host, f.name, edit(email));
    let refused = |email: &str| match send(email) {
        Err(EditRefusal::NoDefault { reason, message }) => {
            assert!(!message.contains('@'), "{message}");
            reason
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(KYC02), "account_mismatch");
    f.signed_in("work", "").await;
    assert_eq!(refused(KYC09), "identity_unconfirmed");
    assert!(send("b\u{2022}\u{2022}\u{2022}@gmail.com").is_err());
    assert_eq!(f.default_account(), None);
    f.signed_in("work", KYC09).await;
    send(KYC09).unwrap();
    assert_eq!(f.default_account().as_deref(), Some("work"));
    assert!(!format!("{:?}", edit(KYC09)).contains("bitkyc"));
}

#[tokio::test]
async fn the_entry_of_an_account_is_found_by_its_full_address() {
    let f = fixture(CLAUDE);
    f.refresh(CLAUDE).await;
    f.signed_in("personal", KYC02).await;
    let unchecked = unconfirmed("work", UnconfirmedReason::NotChecked);
    assert_eq!(f.find(KYC02), matched("personal"));
    assert!(
        matches!(
            f.find(KYC09),
            AccountMatchOutcome::IdentityUnconfirmed { .. }
        ),
        "an unchecked entry could have it"
    );
    assert_eq!(f.switch("work", KYC09), Err(unchecked));
    f.signed_in("work", KYC09).await;
    assert_eq!(f.find(KYC09), matched("work"));
    // Every entry is confirmed as somebody else.
    f.signed_in(CLAUDE, BEA).await;
    let nobody = AccountMatchOutcome::Mismatch { instance_id: None };
    assert_eq!(f.find(ANA), nobody);
}

/// The driver can have saved another account before it says so, and a cancel does not undo that.
#[tokio::test]
async fn an_open_or_cancelled_sign_in_confirms_nobody_until_the_next_check() {
    for before in ["checked", "signed in here"] {
        let f = fixture(CLAUDE);
        f.signed_in("personal", BEA).await;
        if before == "checked" {
            f.signed_in("work", KYC02).await;
        } else {
            let ended = f.sign_in("work", KYC02).await;
            assert_eq!(ended.phase, ProviderAuthPhase::Succeeded);
            f.refresh("work").await;
        }
        assert_eq!(f.switch("work", KYC02), Ok(()), "{before}");
        let flow = f.start("work").await.flow_id.unwrap();
        f.next("work", KYC09);
        f.driver.sign_in(&f.target("work"));
        let open = unconfirmed("work", UnconfirmedReason::SigningIn);
        assert_eq!(f.switch("work", KYC02), Err(open), "{before}");
        let cancelled = f.providers().auth_cancel(&f.host, "work", &flow);
        let cancelled = cancelled.await.unwrap();
        assert_eq!(cancelled.phase, ProviderAuthPhase::Cancelled);
        let unchecked = || Err(unconfirmed("work", UnconfirmedReason::NotChecked));
        assert_eq!(f.switch("work", KYC02), unchecked(), "{before}");
        let not_signed_in = unconfirmed("work", UnconfirmedReason::NotSignedIn);
        assert_eq!(f.outcome(KYC02, &cancelled), not_signed_in);
        // A check that fails says nothing either.
        let odd = |odd| f.driver.odd.lock().unwrap().extend(odd);
        odd(Some(("work".to_owned(), Odd::Fails)));
        f.refresh("work").await;
        assert_eq!(f.switch("work", KYC02), unchecked(), "{before}");
        f.driver.odd.lock().unwrap().clear();
        f.refresh("work").await;
        assert_eq!(f.switch("work", KYC02), Err(mismatch("work")), "{before}");
        assert_eq!(f.switch("work", KYC09), Ok(()), "{before}");
    }
}

/// It can have read the account that a sign-in cancelled meanwhile replaced.
#[tokio::test]
async fn a_check_from_before_a_cancelled_sign_in_confirms_nobody() {
    let f = fixture(CLAUDE);
    f.signed_in("work", KYC02).await;
    let gate = f.driver.hold("work");
    let checks = f.driver.probes_of("work");
    let host = f.host.clone();
    let old = tokio::spawn(async move { host.providers().refresh(&host, Some("work")).await });
    eventually("the check runs", || f.driver.probes_of("work") > checks).await;
    let flow = f.start("work").await.flow_id.unwrap();
    let cancelled = f.providers().auth_cancel(&f.host, "work", &flow);
    cancelled.await.unwrap();
    gate.add_permits(1);
    old.await.unwrap().unwrap();
    let unchecked = unconfirmed("work", UnconfirmedReason::NotChecked);
    assert_eq!(f.switch("work", KYC02), Err(unchecked));
    gate.add_permits(1);
    f.refresh("work").await;
    assert_eq!(f.switch("work", KYC02), Ok(()));
}

#[tokio::test]
async fn one_address_with_several_workspaces_needs_the_account_id() {
    let f = fixture(CODEX);
    f.signed_in("personal", "ana@example.com#own").await;
    assert_eq!(f.switch("personal", ANA), Ok(()), "one entry has it");
    f.signed_in("work", "ana@example.com#team").await;
    let several = unconfirmed("work", UnconfirmedReason::SeveralWorkspaces);
    assert_eq!(f.switch("work", ANA), Err(several));
    let several = unconfirmed("personal", UnconfirmedReason::SeveralWorkspaces);
    assert_eq!(f.find(ANA), several);
    assert_eq!(
        f.switch("work", "ana@example.com#own"),
        Err(mismatch("work"))
    );
    assert_eq!(f.switch("work", "ana@example.com#team"), Ok(()));
    // Its next check fails. It had the address when it was last read, so the address alone is still not enough.
    let failing = ("work".to_owned(), Odd::Fails);
    f.driver.odd.lock().unwrap().extend([failing]);
    f.refresh("work").await;
    let unchecked = unconfirmed("work", UnconfirmedReason::NotChecked);
    assert_eq!(f.switch("work", "ana@example.com#team"), Err(unchecked));
    let several = unconfirmed("personal", UnconfirmedReason::SeveralWorkspaces);
    assert_eq!(f.find(ANA), several);
    assert_eq!(f.switch("personal", "ana@example.com#own"), Ok(()));
}

/// Signed in to another workspace of one address outside GOAT, while the limits could not be read or a session still
/// sends the ones of before.
#[tokio::test]
async fn an_account_id_from_before_the_last_check_confirms_nothing() {
    let f = fixture(CODEX);
    f.signed_in("work", "ana@example.com#own").await;
    assert_eq!(f.switch("work", "ana@example.com#own"), Ok(()));
    let session_reports = |account: &str| {
        let usage = serde_json::from_value(serde_json::json!({
            "providerInstanceId": "work", "accountId": account, "checkedAt": "2026-12-23T00:00:00Z",
            "windows": [],
        }));
        let epoch = f.providers().usage_epoch("work");
        let session = UsageProducer::new("thr_1".into(), 1);
        f.providers().record_usage(
            &f.host,
            Some(&"work".into()),
            epoch,
            session,
            usage.unwrap(),
        );
    };
    // What a session reports takes nothing from the check, and adds nothing to it.
    session_reports("own");
    assert_eq!(f.switch("work", "ana@example.com#own"), Ok(()));
    session_reports("team");
    assert_eq!(
        f.switch("work", "ana@example.com#team"),
        Err(mismatch("work"))
    );
    f.signed_in("work", "ana@example.com#").await;
    let unread = || Err(unconfirmed("work", UnconfirmedReason::NoAccountId));
    assert_eq!(f.switch("work", "ana@example.com#own"), unread());
    session_reports("own");
    assert_eq!(f.switch("work", "ana@example.com#own"), unread());
}

#[tokio::test]
async fn a_duplicate_is_satisfied_only_when_the_other_entry_has_the_expected_account() {
    for name in [CLAUDE, CODEX] {
        let f = fixture(name);
        f.signed_in("personal", KYC02).await;
        let ended = f.sign_in("work", KYC02).await;
        assert_refused(&ended, "personal");
        assert_eq!(f.outcome(KYC02, &ended), already("personal"), "{name}");
        assert_eq!(f.outcome(KYC09, &ended), mismatch("personal"), "{name}");
        assert_eq!(f.flow("work").phase, ProviderAuthPhase::Failed);
        // Nobody can say who the other entry is any more.
        invalidate_probes(&mut f.providers().state.lock().unwrap(), "personal");
        let unchecked = unconfirmed("personal", UnconfirmedReason::NotChecked);
        assert_eq!(f.outcome(KYC02, &ended), unchecked, "{name}");
    }
}

/// The entry was asked during the check, and that answer holds for this sign-in while nothing about the entry changed.
#[tokio::test]
async fn a_duplicate_of_an_entry_that_is_off_is_judged_by_what_it_said() {
    let f = fixture(CLAUDE);
    f.signed_in("personal", KYC02).await;
    f.instance("personal", |i| i.enabled = false);
    f.refresh("personal").await;
    let ended = f.sign_in("work", KYC02).await;
    assert_refused(&ended, "personal");
    assert_eq!(f.outcome(KYC02, &ended), already("personal"));
    assert_eq!(f.outcome(KYC09, &ended), mismatch("personal"));
    let mut other_flow = ended.clone();
    other_flow.flow_id = Some("flow-other".into());
    let unchecked = unconfirmed("personal", UnconfirmedReason::NotChecked);
    assert_eq!(f.outcome(KYC02, &other_flow), unchecked);
    // A sign-in there that is cancelled can have saved another account.
    let flow = f.start("personal").await.flow_id.unwrap();
    let cancelled = f.providers().auth_cancel(&f.host, "personal", &flow);
    cancelled.await.unwrap();
    assert_eq!(f.outcome(KYC02, &ended), unchecked);
}

#[tokio::test]
async fn a_finished_sign_in_is_compared_before_and_after_its_next_check() {
    let f = fixture(CLAUDE);
    f.signed_in("personal", KYC02).await;
    let gate = f.driver.hold("work");
    f.next("work", KYC09);
    f.start("work").await;
    f.finish("work");
    // One reading for the sign-in check. The next check of the row waits.
    gate.add_permits(1);
    let ended = f.ended("work").await;
    assert_eq!(ended.phase, ProviderAuthPhase::Succeeded);
    eventually("the sign-in check is over", || {
        !is_signing_in(&f.providers().state.lock().unwrap(), "work")
    })
    .await;
    assert_eq!(f.outcome(KYC09, &ended), matched("work"));
    assert_eq!(f.outcome(KYC02, &ended), mismatch("work"));
    gate.add_permits(100);
    f.refresh("work").await;
    assert_eq!(f.outcome(KYC09, &ended), matched("work"));
}

/// The sibling said who it is, then its own sign-in ended and can have saved another account.
#[tokio::test]
async fn what_a_sibling_said_is_dropped_when_its_sign_in_ends_during_the_check() {
    let f = fixture(CLAUDE);
    f.signed_in("personal", KYC02).await;
    f.instance("personal", |i| i.enabled = false);
    f.refresh("personal").await;
    let flow = f.start("personal").await.flow_id.unwrap();
    // The default entry is asked too and holds the check up.
    let gate = f.driver.hold(CLAUDE);
    let asked = f.driver.probes_of("personal");
    f.next("work", KYC02);
    f.start("work").await;
    f.finish("work");
    eventually("the sibling is asked", || {
        f.driver.probes_of("personal") > asked
    })
    .await;
    let cancelled = f.providers().auth_cancel(&f.host, "personal", &flow);
    cancelled.await.unwrap();
    gate.add_permits(100);
    let ended = f.ended("work").await;
    assert_refused(&ended, "personal");
    let unchecked = unconfirmed("personal", UnconfirmedReason::NotChecked);
    assert_eq!(f.outcome(KYC02, &ended), unchecked);
}

#[tokio::test]
async fn an_entry_that_signed_out_casts_no_doubt_on_its_old_address() {
    let f = fixture(CODEX);
    f.signed_in("personal", "ana@example.com#own").await;
    f.signed_in("work", "ana@example.com#team").await;
    f.instance("work", |i| i.enabled = false);
    f.refresh("work").await;
    let several = unconfirmed("personal", UnconfirmedReason::SeveralWorkspaces);
    assert_eq!(f.switch("personal", ANA), Err(several));
    let out = f.providers().auth_logout(&f.host, "work").await.unwrap();
    assert_eq!(out.phase, ProviderAuthPhase::Idle);
    assert_eq!(f.switch("personal", ANA), Ok(()));
}
