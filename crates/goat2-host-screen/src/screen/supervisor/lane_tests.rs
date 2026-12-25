// Which cells wait for which, and for how long.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::screen::app_port::{
    AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply, Effect,
};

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
