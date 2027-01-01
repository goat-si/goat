// discipline-allow: test-bloat-ratio real cells on the real engine router prove the lanes of ../lanes.rs
// Which cells wait for which, and for how long.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::screen::app_port::{
    AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply, Effect,
};
use crate::screen::engines::chrome_authorizer::TestChromeAuthorizer;
use crate::screen::engines::{EngineSelection, ExternalTabEngine, RoutingTabPort};
use crate::screen::relay::{TabPort, TabSend};
use goat2_contracts::screen_relay::{
    ScreenRelayThreadKey, ScreenRelayValue, ScreenTabOutcome, ScreenTabRefusalReason,
    ScreenTabRequest,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState, ThreadId};

/// Answers every call at once, except a launch by the thread "holder", which stays in flight until
/// the test lets it go.
#[derive(Default)]
struct HoldingApp {
    held: Notify,
    let_go: Notify,
    launches: AtomicUsize,
}

#[async_trait::async_trait]
impl AppEngine for HoldingApp {
    async fn readiness(&self, _thread: &goat2_contracts::ThreadId) -> AppReadiness {
        AppReadiness::Ready
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        _args: Value,
    ) -> Result<AppReply, AppError> {
        if method == AppMethod::LaunchApp {
            self.launches.fetch_add(1, Ordering::SeqCst);
            if ctx.thread.as_str() == "holder" {
                self.held.notify_one();
                self.let_go.notified().await;
            }
        }
        Ok(AppReply {
            value: serde_json::json!({"apps": []}),
            effect: if method.is_effecting() {
                Effect::Started
            } else {
                Effect::NotSent
            },
            image: None,
        })
    }
}

const LAUNCH: &str = "await screen.launch_app({ name: 'Notes' }); return 'launched'";
const LOOK: &str = "await screen.list_apps(); return 'looked'";

/// Starts the holder's cell and waits until its launch is in flight, so it holds the desktop.
async fn hold_desktop(
    supervisor: &Arc<Supervisor>,
    app: &HoldingApp,
) -> tokio::task::JoinHandle<Result<CellResult, SupervisorError>> {
    let ticket = supervisor.admit("holder").unwrap();
    let holder = supervisor.clone();
    let task =
        tokio::spawn(async move { holder.run(ticket, request("hold", LAUNCH, false)).await });
    tokio::time::timeout(Duration::from_secs(20), app.held.notified())
        .await
        .expect("the holder's launch is in flight");
    task
}

#[tokio::test]
async fn a_cell_that_only_looks_does_not_wait_for_another_threads_input() {
    let app = Arc::new(HoldingApp::default());
    let supervisor = Arc::new(Supervisor::with_app_engine(path(), Some(app.clone())));
    let holder = hold_desktop(&supervisor, &app).await;
    let looked = tokio::time::timeout(
        Duration::from_secs(8),
        cell(&supervisor, "looker", "look", LOOK, false),
    )
    .await
    .expect("a look waited for another thread's input");
    assert_eq!(looked.frame["value"], "looked", "{}", looked.frame);
    app.let_go.notify_one();
    assert_eq!(holder.await.unwrap().unwrap().frame["value"], "launched");
}

#[tokio::test]
async fn an_input_waits_a_bounded_time_and_then_says_so_with_nothing_sent() {
    let app = Arc::new(HoldingApp::default());
    let supervisor = Arc::new(
        Supervisor::with_app_engine(path(), Some(app.clone()))
            .with_screen_wait(Duration::from_millis(300)),
    );
    // The second thread's process is up, so its wait below is only for the desktop.
    cell(&supervisor, "second", "boot", "return 1", false).await;
    let holder = hold_desktop(&supervisor, &app).await;
    let code = "try { await screen.launch_app({ name: 'Notes' }) } catch (e) { return [e.code, e.nothingSent === true] }";
    let refused = cell(&supervisor, "second", "busy", code, false).await;
    assert_eq!(
        refused.frame["value"],
        serde_json::json!(["screen_busy", true]),
        "{}",
        refused.frame
    );
    assert_eq!(app.launches.load(Ordering::SeqCst), 1, "only the holder's");
    assert!(refused.possibly_landed_call_ids.is_empty());
    assert!(refused.timing.lane_ms >= 300, "{:?}", refused.timing);
    assert_eq!(
        refused.timing.waited_ms(),
        refused.timing.slot_ms + refused.timing.lane_ms
    );

    app.let_go.notify_one();
    holder.await.unwrap().unwrap();
    let after = cell(&supervisor, "second", "free", LAUNCH, false).await;
    assert_eq!(
        after.frame["value"], "launched",
        "the desktop is free again"
    );
}

#[tokio::test]
async fn a_screen_cell_waits_a_bounded_time_for_a_slot() {
    let supervisor = Arc::new(
        Supervisor::with_app_engine(path(), None).with_screen_wait(Duration::from_millis(200)),
    );
    let running: Vec<_> = (0..super::super::CAPACITY)
        .map(|n| supervisor.admit(&format!("t{n}")).unwrap())
        .collect();
    let ticket = supervisor.admit("late").unwrap();
    let began = Instant::now();
    let answer = supervisor
        .run(ticket, request("late", "return 1", false))
        .await;
    assert!(
        matches!(answer, Err(SupervisorError::ScreenBusy)),
        "{:?}",
        answer.map(|result| result.frame)
    );
    assert!(began.elapsed() < Duration::from_secs(8));
    drop(running);
    assert_eq!(
        cell(&supervisor, "late", "again", "return 1", false)
            .await
            .frame["value"],
        1
    );
}

/// Only a group of app calls takes its surface later, as a whole. The same mark on another call must
/// not let it past.
#[tokio::test]
async fn a_batch_mark_on_a_phone_call_does_not_skip_the_wait() {
    use crate::screen::lanes::{CellLanes, SCREEN_WAIT, Surface};
    let supervisor = Arc::new(
        Supervisor::with_app_engine(path(), None).with_screen_wait(Duration::from_millis(200)),
    );
    let other = CellLanes::new(supervisor.lanes.clone().unwrap(), SCREEN_WAIT);
    let deadline = tokio::time::Instant::now() + SCREEN_WAIT;
    assert!(other.enter(Surface::Phone, deadline).await);
    let code = "try { await screen.phone_tap({ x: 1, y: 1, batch: { index: 0, size: 2 } }) } catch (e) { return e.code }";
    let answer = cell(&supervisor, "caller", "tap", code, false).await;
    assert_eq!(answer.frame["value"], "screen_busy", "{}", answer.frame);
}

/// The pages behind GOAT browser, the Chrome extension and the Aside CLI. A tab is named by the last
/// part of its URL. An action on a gated tab reports the engine that got it and stays in flight until
/// the test opens the gate.
struct GatedTabs {
    gates: std::collections::HashMap<&'static str, tokio::sync::Semaphore>,
    in_flight: tokio::sync::mpsc::UnboundedSender<(BrowserEngine, String)>,
    /// Tabs the person took over.
    taken: std::sync::Mutex<Vec<&'static str>>,
    /// Every action in the order it started ("+") and ended ("-"), by thread.
    log: std::sync::Mutex<Vec<String>>,
}

type InFlight = tokio::sync::mpsc::UnboundedReceiver<(BrowserEngine, String)>;

impl GatedTabs {
    fn open_gate(&self, tab: &str) {
        self.gates[tab].add_permits(1);
    }

    fn note(&self, mark: char, thread_key: &ScreenRelayThreadKey) {
        let thread = thread_key.as_str().trim_start_matches("env:");
        self.log.lock().unwrap().push(format!("{mark}{thread}"));
    }

    async fn answer(
        &self,
        engine: BrowserEngine,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
    ) -> TabSend {
        let bound = |id: &str| crate::screen::relay::fake::tab(thread_key.as_str(), id, 1);
        let tab_ref = match &request {
            ScreenTabRequest::Open { url } | ScreenTabRequest::OpenInEngine { url, .. } => {
                bound(url.as_str().rsplit('/').next().unwrap())
            }
            // As the extension engine does, whichever way the claim named the tab.
            ScreenTabRequest::ClaimExternalTab { tab_id, .. } => {
                bound(&format!("chrome:work:{}", tab_id.as_str()))
            }
            ScreenTabRequest::History { tab_ref, .. } => {
                let id = tab_ref.tab_id.as_str().to_owned();
                if self.taken.lock().unwrap().iter().any(|tab| *tab == id) {
                    return TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::UserInControl,
                        receipt: None,
                        diagnostic: None,
                    });
                }
                self.note('+', thread_key);
                if let Some(gate) = self.gates.get(id.as_str()) {
                    self.in_flight.send((engine, id)).unwrap();
                    gate.acquire().await.unwrap().forget();
                }
                self.note('-', thread_key);
                tab_ref.clone()
            }
            other => panic!("unexpected request {other:?}"),
        };
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: ScreenRelayValue::new(
                serde_json::json!({"url": "https://tabs.test/", "tabId": tab_ref.tab_id}),
            ),
            tab_ref: Some(tab_ref),
            truncated: false,
            receipt: None,
        })
    }
}

#[async_trait::async_trait]
impl TabPort for GatedTabs {
    fn thread_key(&self, thread: &ThreadId) -> Option<ScreenRelayThreadKey> {
        ScreenRelayThreadKey::new(format!("env:{}", thread.as_str()))
    }

    async fn send(
        &self,
        thread: &ThreadId,
        request: ScreenTabRequest,
        _deadline: tokio::time::Instant,
    ) -> TabSend {
        let key = self.thread_key(thread).unwrap();
        self.answer(BrowserEngine::Builtin, &key, request).await
    }
}

struct External(BrowserEngine, Arc<GatedTabs>);

#[async_trait::async_trait]
impl ExternalTabEngine for External {
    fn engine(&self) -> BrowserEngine {
        self.0.clone()
    }

    async fn diagnose(&self) -> EngineDiagnosis {
        EngineDiagnosis {
            device: "mac".into(),
            engine: self.0.clone(),
            state: EngineDiagnosisState::Ready,
            next_step: None,
            checked_at: "2027-01-01T00:00:00Z".into(),
        }
    }

    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        _deadline: tokio::time::Instant,
    ) -> TabSend {
        self.1.answer(self.0.clone(), thread_key, request).await
    }
}

/// A supervisor on the host's own router, with the three engines side by side.
fn tab_supervisor(gated: &[&'static str]) -> (Arc<Supervisor>, Arc<GatedTabs>, InFlight) {
    let (in_flight, seen) = tokio::sync::mpsc::unbounded_channel();
    let gates = gated
        .iter()
        .map(|tab| (*tab, tokio::sync::Semaphore::new(0)))
        .collect();
    let tabs = Arc::new(GatedTabs {
        gates,
        in_flight,
        taken: Default::default(),
        log: Default::default(),
    });
    let externals: Vec<Arc<dyn ExternalTabEngine>> = vec![
        Arc::new(External(BrowserEngine::Chrome, tabs.clone())),
        Arc::new(External(BrowserEngine::Aside, tabs.clone())),
    ];
    let router = RoutingTabPort::new(tabs.clone(), externals, EngineSelection::Default, "mac");
    router.set_chrome_authorizer(Arc::new(TestChromeAuthorizer));
    let supervisor = Supervisor::with_app_engine(path(), None)
        .with_tab_port(Some(Arc::new(router)))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::AllowAllBrowserPolicy,
        ))
        .with_screen_wait(Duration::from_millis(300));
    (Arc::new(supervisor), tabs, seen)
}

/// Runs `code` as a cell of its own thread and answers its value.
fn spawn_cell(
    supervisor: &Arc<Supervisor>,
    thread: &'static str,
    code: String,
) -> tokio::task::JoinHandle<Value> {
    let supervisor = supervisor.clone();
    tokio::spawn(async move {
        let code = format!("try {{ {code} }} catch (e) {{ return e.code }}");
        let result = cell(&supervisor, thread, thread, &code, false).await;
        result.frame["value"].clone()
    })
}

fn act_on(tab: &str, engine: &str) -> String {
    format!(
        "const t = await screen.openTab({{ url: 'https://tabs.test/{tab}', engine: '{engine}' }}); await t.back(); return 'acted';"
    )
}

async fn next_in_flight(seen: &mut InFlight) -> (BrowserEngine, String) {
    tokio::time::timeout(Duration::from_secs(20), seen.recv())
        .await
        .expect("another cell's tab held this action back")
        .unwrap()
}

#[tokio::test]
async fn built_in_chrome_extension_and_aside_cli_cells_act_at_the_same_time() {
    // Two tabs of one engine as well, so the tab counts and not the engine.
    let all = [
        ("one", BrowserEngine::Builtin, "tab-1"),
        ("two", BrowserEngine::Builtin, "tab-2"),
        ("three", BrowserEngine::Chrome, "chrome:work:7"),
        ("four", BrowserEngine::Aside, "aside-1"),
    ];
    let (supervisor, tabs, mut seen) = tab_supervisor(&all.clone().map(|(_, _, tab)| tab));
    let cells = all
        .clone()
        .map(|(thread, engine, tab)| spawn_cell(&supervisor, thread, act_on(tab, engine.as_str())));
    // No gate is open yet, so every action seen here is still in flight.
    let mut acting = Vec::new();
    for _ in &all {
        acting.push(next_in_flight(&mut seen).await);
    }
    for (_, engine, tab) in all {
        assert!(acting.contains(&(engine, tab.to_owned())), "{acting:?}");
        tabs.open_gate(tab);
    }
    for cell in cells {
        assert_eq!(cell.await.unwrap(), "acted");
    }
}

/// The second thread names the tab by its bare Chrome number: still the same tab.
#[tokio::test]
async fn cells_on_one_tab_take_turns_however_they_name_it() {
    let (supervisor, tabs, mut seen) = tab_supervisor(&["chrome:work:42"]);
    let first = spawn_cell(&supervisor, "first", act_on("chrome:work:42", "chrome"));
    next_in_flight(&mut seen).await;
    // A target beside the id does not hide which tab is claimed.
    let claim = "const own = await screen.openTab({ url: 'https://tabs.test/own' }); const t = await screen.claim_external_tab({ targetRef: own.targetRef, engine: 'chrome', tabId: '42' }); await screen.back_tab({ targetRef: t.targetRef }); return 'acted';";
    let refused = spawn_cell(&supervisor, "second", claim.into()).await;
    assert_eq!(refused.unwrap(), "screen_busy");

    tabs.open_gate("chrome:work:42");
    assert_eq!(first.await.unwrap(), "acted");
    tabs.open_gate("chrome:work:42");
    let second = spawn_cell(&supervisor, "second", claim.into());
    assert_eq!(second.await.unwrap(), "acted");
    assert_eq!(
        *tabs.log.lock().unwrap(),
        ["+first", "-first", "+second", "-second"]
    );
}

#[tokio::test]
async fn a_takeover_gives_up_that_tab_only() {
    let (supervisor, tabs, mut seen) = tab_supervisor(&["chrome:work:2", "chrome:work:3"]);
    let other = spawn_cell(&supervisor, "other", act_on("chrome:work:2", "chrome"));
    assert_eq!(next_in_flight(&mut seen).await.1, "chrome:work:2");

    // This cell is refused two tabs, one of them inside a batch, and goes on with a third one, so it is
    // still running below.
    tabs.taken
        .lock()
        .unwrap()
        .extend(["chrome:work:1", "chrome:work:4"]);
    let code = format!(
        "const open = (n) => screen.openTab({{ url: 'https://tabs.test/chrome:work:' + n, engine: 'chrome' }}); \
         const a = await open(1); const one = await a.back().catch((e) => e.code); \
         const b = await open(4); const four = (await b.batch([{{ method: 'back' }}])).haltReason; {}",
        act_on("chrome:work:3", "chrome").replace("'acted'", "[one, four]")
    );
    let yielding = spawn_cell(&supervisor, "yielding", code);
    assert_eq!(next_in_flight(&mut seen).await.1, "chrome:work:3");

    // A tab it gave up answers for the person, not for a cell that no longer uses it.
    for (thread, id) in [("late-1", 1), ("late-4", 4)] {
        let claim = format!(
            "const t = await screen.claimTab({{ engine: 'chrome', tabId: '{id}' }}); await t.back(); return 'acted';"
        );
        let refused = spawn_cell(&supervisor, thread, claim).await;
        assert_eq!(refused.unwrap(), "user_in_control", "tab {id}");
    }

    tabs.open_gate("chrome:work:2");
    tabs.open_gate("chrome:work:3");
    assert_eq!(other.await.unwrap(), "acted");
    let refused = serde_json::json!(["user_in_control", "user_in_control"]);
    assert_eq!(yielding.await.unwrap(), refused);
}
