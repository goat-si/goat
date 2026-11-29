//! Ported from GOAT v1 `apps/server/src/preview/PreviewHandoffs.test.ts` @ 916b5ccc1b2, with the
//! 15 s timer checks replaced by the host events that trigger them in GOAT 2.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{RequestId, RunId, ThreadId};

use super::*;
use crate::secrets::requests::LedgerError;

const REASON: &str = "Sign in with the code from your phone.";
const START: i64 = 1_800_000_000_000;

fn thread() -> ThreadId {
    "thread-1".into()
}
fn run() -> RunId {
    "run-1".into()
}
fn tab() -> Target {
    Target::Browser {
        tab_id: "tab-1".into(),
    }
}
fn desktop() -> Target {
    Target::Desktop {
        control_id: "control:1".into(),
    }
}

struct Rec {
    thread_id: ThreadId,
    key: String,
    state: HandoffState,
    actor: Option<Actor>,
}

#[derive(Default)]
struct FakeLedger {
    records: Mutex<HashMap<RequestId, Rec>>,
    /// Every applied write, in order (v1 harness `settled`).
    settled: Mutex<Vec<HandoffState>>,
    /// End writes that fail before one goes through (v1 `failedWrites`).
    failing: AtomicUsize,
    /// Turns a person stopped.
    stopped_runs: Mutex<Vec<RunId>>,
    /// Reading a turn fails (v1 `runReads.broken`).
    asker_broken: AtomicBool,
}

impl FakeLedger {
    fn state(&self, id: &RequestId) -> (HandoffState, Option<Actor>) {
        let records = self.records.lock().unwrap();
        let rec = &records[id];
        (rec.state, rec.actor.clone())
    }
    fn settled(&self) -> Vec<HandoffState> {
        self.settled.lock().unwrap().clone()
    }
    /// An answer in the thread (v1 `handoff.transition` dispatched directly).
    fn end_in_thread(&self, id: &RequestId, state: HandoffState) {
        let mut records = self.records.lock().unwrap();
        let rec = records.get_mut(id).unwrap();
        rec.state = state;
        rec.actor = Some(Actor::Client {
            label: "Phone".into(),
        });
    }
}

#[async_trait]
impl HandoffLedger for FakeLedger {
    async fn open_requests(&self, thread_id: &ThreadId) -> Result<Vec<OpenRecord>, LedgerError> {
        Ok(self
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, r)| r.thread_id == *thread_id && r.state.is_pending())
            .map(|(id, r)| OpenRecord {
                request_id: id.clone(),
                key: r.key.clone(),
            })
            .collect())
    }
    async fn open(&self, thread_id: &ThreadId, request: &NewHandoff) -> Result<(), LedgerError> {
        self.records.lock().unwrap().insert(
            request.request_id.clone(),
            Rec {
                thread_id: thread_id.clone(),
                key: request.resolved.target.key(thread_id),
                state: HandoffState::Pending,
                actor: None,
            },
        );
        Ok(())
    }
    async fn read(
        &self,
        _thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<Option<HandoffState>, LedgerError> {
        Ok(self
            .records
            .lock()
            .unwrap()
            .get(request_id)
            .map(|r| r.state))
    }
    async fn transition(
        &self,
        _thread_id: &ThreadId,
        request_id: &RequestId,
        state: HandoffState,
        actor: &Actor,
        _retry: bool,
    ) -> Result<(), LedgerError> {
        if state != HandoffState::Opened
            && self
                .failing
                .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                .is_ok()
        {
            return Err(LedgerError("the record write failed".into()));
        }
        let mut records = self.records.lock().unwrap();
        let Some(rec) = records.get_mut(request_id) else {
            return Err(LedgerError("not found".into()));
        };
        if rec.state.is_pending() {
            rec.state = state;
            rec.actor = Some(actor.clone());
            self.settled.lock().unwrap().push(state);
        }
        Ok(())
    }
    async fn asker(&self, _thread_id: &ThreadId, run_id: &RunId) -> Result<Asker, LedgerError> {
        if self.asker_broken.load(Ordering::SeqCst) {
            return Err(LedgerError("busy".into()));
        }
        Ok(if self.stopped_runs.lock().unwrap().contains(run_id) {
            Asker::Stopped
        } else {
            Asker::Live
        })
    }
    async fn all_open(&self) -> Result<Vec<(ThreadId, RequestId)>, LedgerError> {
        Ok(self
            .records
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, r)| r.state.is_pending())
            .map(|(id, r)| (r.thread_id.clone(), id.clone()))
            .collect())
    }
}

/// One agent tab and one computer use control (v1 harness `world`).
struct FakeTarget {
    /// `<key>:true` on hold, `<key>:false` on release (v1 `desktop` log, for tabs too).
    holds: Mutex<Vec<String>>,
    hold_ok: AtomicBool,
    notices: Mutex<Vec<Notice>>,
}

impl Default for FakeTarget {
    fn default() -> Self {
        Self {
            holds: Mutex::new(Vec::new()),
            hold_ok: AtomicBool::new(true),
            notices: Mutex::new(Vec::new()),
        }
    }
}

impl FakeTarget {
    fn holds(&self) -> Vec<String> {
        self.holds.lock().unwrap().clone()
    }
    /// Held now: the last entry for the key is a hold.
    fn held(&self, target: &Target) -> bool {
        let key = target.key(&thread());
        self.holds()
            .iter()
            .rev()
            .find(|h| h.starts_with(&key))
            .is_some_and(|h| h.ends_with(":true"))
    }
}

#[async_trait]
impl HandoffTarget for FakeTarget {
    async fn resolve(
        &self,
        thread_id: &ThreadId,
        tab_id: Option<&str>,
    ) -> Result<Resolved, String> {
        if *thread_id != thread() {
            return Err("This thread has no agent browser tab.".into());
        }
        Ok(match tab_id {
            Some("tab-1") | Some("tab-2") | Some("tab-3") | Some("tab-4") => Resolved {
                target: Target::Browser {
                    tab_id: tab_id.unwrap().into(),
                },
                title: "Finish a step in Sign in".into(),
                location: "The agent's browser tab on this environment.".into(),
            },
            Some(other) => {
                return Err(format!(
                    "This thread has no agent browser tab {other}. Pass a tabId from goat_preview_status."
                ));
            }
            None => Resolved {
                target: desktop(),
                title: "Finish a step on this computer".into(),
                location: "The computer this environment runs on.".into(),
            },
        })
    }
    async fn hold(
        &self,
        thread_id: &ThreadId,
        target: &Target,
        _reason: &str,
        _id: &RequestId,
    ) -> bool {
        if !self.hold_ok.load(Ordering::SeqCst) {
            return false;
        }
        self.holds
            .lock()
            .unwrap()
            .push(format!("{}:true", target.key(thread_id)));
        true
    }
    async fn release(&self, thread_id: &ThreadId, target: &Target) {
        self.holds
            .lock()
            .unwrap()
            .push(format!("{}:false", target.key(thread_id)));
    }
    async fn note_hand_back(&self, _thread_id: &ThreadId, _target: &Target, notice: Notice) {
        self.notices.lock().unwrap().push(notice);
    }
}

struct World {
    handoffs: Handoffs,
    ledger: Arc<FakeLedger>,
    target: Arc<FakeTarget>,
    clock: Arc<AtomicI64>,
}

impl World {
    fn new() -> Self {
        Self::on(
            Arc::new(FakeLedger::default()),
            Arc::new(AtomicI64::new(START)),
        )
    }
    fn on(ledger: Arc<FakeLedger>, clock: Arc<AtomicI64>) -> Self {
        let target = Arc::new(FakeTarget::default());
        let now = clock.clone();
        let handoffs = Handoffs::new(
            ledger.clone(),
            target.clone(),
            Arc::new(move || now.load(Ordering::SeqCst)),
        );
        Self {
            handoffs,
            ledger,
            target,
            clock,
        }
    }
    async fn ask(&self, tab_id: Option<&str>) -> Result<Requested, HandoffError> {
        self.ask_with(tab_id, REASON).await
    }
    async fn ask_with(
        &self,
        tab_id: Option<&str>,
        reason: &str,
    ) -> Result<Requested, HandoffError> {
        self.handoffs
            .request(&thread(), Some(&run()), reason, tab_id)
            .await
    }
    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }
    fn agent() -> Actor {
        Actor::Agent {
            thread_id: thread(),
        }
    }
}

fn tab_key() -> String {
    tab().key(&thread())
}
fn desktop_key() -> String {
    desktop().key(&thread())
}

#[tokio::test]
async fn holds_an_agents_tab_until_they_hand_it_back_which_completes_the_request() {
    let w = World::new();
    let result = w.ask(Some("tab-1")).await.unwrap();
    assert_eq!(w.ledger.state(&result.request_id).0, HandoffState::Pending);
    assert!(w.target.held(&tab()));
    assert!(result.message.starts_with(&format!(
        "A person was asked: {REASON} Do not act on this tab"
    )));
    // Asking again while it is open returns the same request.
    assert_eq!(
        w.ask(Some("tab-1")).await.unwrap().request_id,
        result.request_id
    );
    assert_eq!(w.target.holds().len(), 1);
    // Taking it opens the request; handing it back completes it.
    w.handoffs
        .target_changed(&thread(), &tab(), &result.request_id, Change::Taken)
        .await;
    w.handoffs
        .target_changed(&thread(), &tab(), &result.request_id, Change::HandedBack)
        .await;
    assert_eq!(
        w.ledger.settled(),
        [HandoffState::Opened, HandoffState::Completed]
    );
    assert_eq!(
        w.ledger.state(&result.request_id),
        (HandoffState::Completed, Some(screen()))
    );
    assert!(!w.target.held(&tab()));
}

#[tokio::test]
async fn frees_the_tab_when_the_request_ends_in_the_thread_without_settling_it_again() {
    let w = World::new();
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.ledger.end_in_thread(&id, HandoffState::Declined);
    w.handoffs.record_ended(&id, HandoffState::Declined).await;
    assert!(!w.target.held(&tab()));
    assert!(w.ledger.settled().is_empty());
}

#[tokio::test]
async fn holds_only_the_asking_agents_desktop_control_until_the_person_hands_it_back() {
    let w = World::new();
    let result = w.ask(None).await.unwrap();
    assert!(result.message.contains("Do not act on this screen"));
    assert_eq!(w.target.holds(), [format!("{}:true", desktop_key())]);
    w.handoffs.taken(&desktop_key()).await;
    assert_eq!(w.ledger.settled(), [HandoffState::Opened]);
    w.handoffs.hand_back(&desktop_key()).await.unwrap();
    assert_eq!(
        w.ledger.settled(),
        [HandoffState::Opened, HandoffState::Completed]
    );
    assert_eq!(
        w.target.holds(),
        [
            format!("{}:true", desktop_key()),
            format!("{}:false", desktop_key())
        ]
    );
    assert!(w.handoffs.request_at(&desktop_key()).await.is_none());
}

#[tokio::test]
async fn cancels_a_desktop_request_once_a_person_stops_its_control_as_the_agents_own_end() {
    let w = World::new();
    let id = w.ask(None).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &desktop(), &id, Change::Stopped)
        .await;
    // A person's Stop is recorded as the agent's own end, so the stopped agent is not woken.
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
    assert!(w.handoffs.request_at(&desktop_key()).await.is_none());
}

#[tokio::test]
async fn cancels_a_desktop_request_when_its_control_expires_or_is_replaced() {
    let w = World::new();
    let id = w.ask(None).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &desktop(), &id, Change::Ended)
        .await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(Actor::Server))
    );
    assert!(!w.target.held(&desktop()));
}

#[tokio::test]
async fn cancels_requests_a_restart_left_with_nothing_held() {
    let ledger = Arc::new(FakeLedger::default());
    let clock = Arc::new(AtomicI64::new(START));
    let before = World::on(ledger.clone(), clock.clone());
    let id = before.ask(Some("tab-1")).await.unwrap().request_id;
    // A fresh service on the same records: the tabs and their holds are gone.
    let after = World::on(ledger.clone(), clock);
    after.handoffs.cancel_orphans().await;
    assert_eq!(
        ledger.state(&id),
        (HandoffState::Cancelled, Some(Actor::Server))
    );
}

#[tokio::test]
async fn ignores_a_late_hand_back_of_an_earlier_request_when_a_newer_one_holds_the_tab() {
    let w = World::new();
    let first = w
        .ask_with(Some("tab-1"), "Step A")
        .await
        .unwrap()
        .request_id;
    // The thread declines A and the agent asks for B before A's hand back is handled.
    w.ledger.end_in_thread(&first, HandoffState::Declined);
    w.handoffs
        .record_ended(&first, HandoffState::Declined)
        .await;
    let second = w
        .ask_with(Some("tab-1"), "Step B")
        .await
        .unwrap()
        .request_id;
    assert_ne!(first, second);
    w.handoffs
        .target_changed(&thread(), &tab(), &first, Change::HandedBack)
        .await;
    assert_eq!(w.ledger.state(&second).0, HandoffState::Pending);
    assert!(w.target.held(&tab()));
    // B's own end is what settles B.
    w.handoffs
        .target_changed(&thread(), &tab(), &second, Change::Ended)
        .await;
    assert_eq!(w.ledger.state(&second).0, HandoffState::Cancelled);
}

#[tokio::test]
async fn ends_a_request_without_a_wake_when_a_person_archives_the_thread() {
    let w = World::new();
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs.thread_ended(&thread(), None).await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
    assert!(!w.target.held(&tab()));
}

#[tokio::test]
async fn leaves_a_newer_turns_request_held_when_a_stop_of_an_earlier_turn_arrives_late() {
    let w = World::new();
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .thread_ended(&thread(), Some(&"run:earlier".into()))
        .await;
    assert!(w.target.held(&tab()));
    assert!(w.ledger.settled().is_empty());
    w.handoffs.thread_ended(&thread(), Some(&run())).await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
    assert!(!w.target.held(&tab()));
}

#[tokio::test]
async fn keeps_a_desktop_request_held_when_its_hand_back_is_not_recorded_and_says_so() {
    let w = World::new();
    w.ledger.failing.store(1, Ordering::SeqCst);
    let id = w.ask(None).await.unwrap().request_id;
    assert_eq!(
        w.handoffs.hand_back(&desktop_key()).await,
        Err(HandoffError::Unavailable)
    );
    assert!(w.target.held(&desktop()));
    assert_eq!(w.ledger.state(&id).0, HandoffState::Pending);
    assert!(w.handoffs.has_owed().await);
    // The person sees the error and hands it back again.
    w.handoffs.hand_back(&desktop_key()).await.unwrap();
    assert_eq!(w.ledger.state(&id).0, HandoffState::Completed);
    assert!(!w.target.held(&desktop()));
    assert!(!w.handoffs.has_owed().await);
}

#[tokio::test]
async fn keeps_a_tab_held_when_a_hand_back_on_its_stream_is_not_recorded_until_a_check_records_it()
{
    let w = World::new();
    w.ledger.failing.store(1, Ordering::SeqCst);
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::Taken)
        .await;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::HandedBack)
        .await;
    assert!(w.target.held(&tab()));
    // The person who handed it back sees that it did not take.
    assert_eq!(*w.target.notices.lock().unwrap(), [Notice::Unsaved]);
    assert!(w.handoffs.has_owed().await);
    w.handoffs.reconcile().await;
    assert_eq!(
        w.ledger.settled(),
        [HandoffState::Opened, HandoffState::Completed]
    );
    assert!(!w.target.held(&tab()));
}

#[tokio::test]
async fn ends_a_tabs_request_as_the_agents_own_when_a_person_stops_it_after_an_unrecorded_hand_back()
 {
    let w = World::new();
    w.ledger.failing.store(1, Ordering::SeqCst);
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::HandedBack)
        .await;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::Stopped)
        .await;
    w.handoffs.reconcile().await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
}

#[tokio::test]
async fn retries_a_stop_whose_record_write_failed_so_the_stopped_agent_is_never_woken() {
    let w = World::new();
    w.ledger.failing.store(1, Ordering::SeqCst);
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::Stopped)
        .await;
    assert!(!w.target.held(&tab()));
    assert_eq!(w.ledger.state(&id).0, HandoffState::Pending);
    // Past the request's own deadline it stays the agent's end, which wakes nobody.
    w.advance(31 * 60 * 1000);
    w.handoffs.expire_due().await;
    w.handoffs.reconcile().await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
}

#[tokio::test]
async fn ends_an_unrecorded_hand_back_as_a_stop_when_a_person_stops_the_turn_meanwhile() {
    let w = World::new();
    w.ledger.failing.store(1, Ordering::SeqCst);
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::HandedBack)
        .await;
    // The turn is stopped while no event reaches the service; the next check sees both.
    w.ledger.stopped_runs.lock().unwrap().push(run());
    w.handoffs.reconcile().await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
    // A hand back again before any check: the Stop is what ends it.
    assert!(!w.target.held(&tab()));
}

#[tokio::test]
async fn frees_the_desktop_and_says_so_when_the_request_expired_before_the_hand_back() {
    let w = World::new();
    let id = w.ask(None).await.unwrap().request_id;
    w.advance(31 * 60 * 1000);
    assert_eq!(
        w.handoffs.hand_back(&desktop_key()).await,
        Err(HandoffError::Expired)
    );
    assert!(!w.target.held(&desktop()));
    assert_eq!(w.ledger.state(&id).0, HandoffState::Expired);
}

#[tokio::test]
async fn writes_nothing_for_a_hand_back_while_the_asking_turn_cannot_be_read() {
    let w = World::new();
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::Taken)
        .await;
    w.ledger.asker_broken.store(true, Ordering::SeqCst);
    w.ledger.stopped_runs.lock().unwrap().push(run());
    assert_eq!(
        w.handoffs.hand_back(&tab_key()).await,
        Err(HandoffError::Unavailable)
    );
    // Still waiting for the person, as the take left it.
    assert_eq!(w.ledger.state(&id).0, HandoffState::Opened);
    assert!(w.target.held(&tab()));
    w.handoffs.reconcile().await;
    assert_eq!(w.ledger.state(&id).0, HandoffState::Opened);
    // Once the turn reads again, the check finds the Stop.
    w.ledger.asker_broken.store(false, Ordering::SeqCst);
    w.handoffs.reconcile().await;
    assert_eq!(
        w.ledger.state(&id),
        (HandoffState::Cancelled, Some(World::agent()))
    );
}

#[tokio::test]
async fn frees_the_tab_and_tells_its_viewers_when_a_hand_back_comes_after_the_request_expired() {
    let w = World::new();
    let id = w.ask(Some("tab-1")).await.unwrap().request_id;
    w.advance(31 * 60 * 1000);
    w.handoffs
        .target_changed(&thread(), &tab(), &id, Change::HandedBack)
        .await;
    assert_eq!(*w.target.notices.lock().unwrap(), [Notice::Expired]);
    assert!(!w.target.held(&tab()));
    assert_eq!(w.ledger.state(&id).0, HandoffState::Expired);
}

#[tokio::test]
async fn the_deadline_expires_a_held_request_and_frees_its_target() {
    let w = World::new();
    let result = w.ask(Some("tab-1")).await.unwrap();
    assert_eq!(result.expires_at, START + REQUEST_MS);
    assert_eq!(w.handoffs.next_deadline().await, Some(START + REQUEST_MS));
    w.advance(REQUEST_MS - 1);
    w.handoffs.expire_due().await;
    assert!(w.target.held(&tab()));
    w.advance(1);
    w.handoffs.expire_due().await;
    assert_eq!(
        w.ledger.state(&result.request_id),
        (HandoffState::Expired, Some(Actor::Server))
    );
    assert!(!w.target.held(&tab()));
    assert_eq!(w.handoffs.next_deadline().await, None);
}

#[tokio::test]
async fn one_request_per_tab_and_at_most_three_open_per_thread() {
    let w = World::new();
    for tab_id in ["tab-1", "tab-2", "tab-3"] {
        w.ask(Some(tab_id)).await.unwrap();
    }
    assert_eq!(
        w.ask(Some("tab-4")).await.unwrap_err(),
        HandoffError::LimitReached
    );
    // Asking again for a held tab is not a fourth request.
    assert!(w.ask(Some("tab-2")).await.is_ok());
}

#[tokio::test]
async fn asking_needs_a_running_turn_a_known_target_and_a_short_step() {
    let w = World::new();
    assert_eq!(
        w.handoffs
            .request(&thread(), None, REASON, Some("tab-1"))
            .await
            .unwrap_err(),
        HandoffError::ParentNotActive
    );
    assert!(matches!(
        w.ask(Some("tab-9")).await,
        Err(HandoffError::InvalidRequest(m)) if m.contains("no agent browser tab tab-9")
    ));
    assert!(matches!(
        w.ask_with(Some("tab-1"), "  ").await,
        Err(HandoffError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.ask_with(Some("tab-1"), &"x".repeat(501)).await,
        Err(HandoffError::InvalidRequest(_))
    ));
}

#[tokio::test]
async fn a_tab_that_closed_before_the_hold_cancels_the_request_and_tells_the_agent() {
    let w = World::new();
    w.target.hold_ok.store(false, Ordering::SeqCst);
    assert!(matches!(
        w.ask(Some("tab-1")).await,
        Err(HandoffError::InvalidRequest(m)) if m.contains("closed or was stopped")
    ));
    let records = w.ledger.records.lock().unwrap();
    let rec = records.values().next().unwrap();
    assert_eq!(rec.state, HandoffState::Cancelled);
    assert_eq!(rec.actor, Some(World::agent()));
}

#[test]
fn target_keys_match_v1_session_ids() {
    let thread_id: ThreadId = "thread:a b/c".into();
    assert_eq!(
        Target::Browser {
            tab_id: "tab 1".into()
        }
        .key(&thread_id),
        "browser:thread%3Aa%20b%2Fc:tab%201"
    );
    assert_eq!(desktop().key(&thread_id), "desktop:control:1");
}

// Vault delegation (owner 2026-11-29): 60 s timeout, then stage 0 at once, no retry.

mod vault {
    use super::*;
    use crate::secrets::vault_delegation::*;
    use std::time::Duration;

    struct Delegate {
        calls: AtomicUsize,
        outcome: Option<Result<(), DelegationError>>,
        after: Duration,
    }

    #[async_trait]
    impl VaultDelegate for Delegate {
        async fn sign_in(
            &self,
            _thread_id: &ThreadId,
            _origin: &str,
        ) -> Result<(), DelegationError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(self.after).await;
            match self.outcome {
                Some(outcome) => outcome,
                None => std::future::pending().await,
            }
        }
    }

    fn delegate(outcome: Option<Result<(), DelegationError>>, after_secs: u64) -> Delegate {
        Delegate {
            calls: AtomicUsize::new(0),
            outcome,
            after: Duration::from_secs(after_secs),
        }
    }

    async fn delegate_once(w: &World, d: &Delegate) -> Delegated {
        sign_in_or_hand_off(
            d,
            &w.handoffs,
            &thread(),
            Some(&run()),
            "https://example.com",
            "tab-1",
            VAULT_DELEGATION_TIMEOUT,
        )
        .await
        .unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_delegated_sign_in_that_finishes_in_time_asks_nobody() {
        let w = World::new();
        let d = delegate(Some(Ok(())), 59);
        assert!(matches!(delegate_once(&w, &d).await, Delegated::SignedIn));
        assert_eq!(d.calls.load(Ordering::SeqCst), 1);
        assert!(w.ledger.records.lock().unwrap().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_delegated_sign_in_that_takes_60_seconds_falls_back_to_the_person() {
        let w = World::new();
        let d = delegate(None, 0);
        let Delegated::HandedOff { reason, request } = delegate_once(&w, &d).await else {
            panic!("expected a fallback");
        };
        assert_eq!(reason, FallbackReason::TimedOut);
        assert_eq!(d.calls.load(Ordering::SeqCst), 1, "no retry");
        // The person is asked on that tab, with the reason.
        assert!(w.target.held(&tab()));
        assert!(
            request.message.contains("did not finish within 60 seconds"),
            "{}",
            request.message
        );
        assert_eq!(w.ledger.state(&request.request_id).0, HandoffState::Pending);
    }

    #[tokio::test(start_paused = true)]
    async fn a_delegated_sign_in_that_fails_falls_back_at_once_with_its_reason() {
        for (error, text) in [
            (DelegationError::Locked, "is locked"),
            (DelegationError::NoLogin, "no login for this site"),
            (DelegationError::Unavailable, "not available"),
            (DelegationError::Failed, "could not sign in"),
        ] {
            let w = World::new();
            let d = delegate(Some(Err(error)), 1);
            let started = tokio::time::Instant::now();
            let Delegated::HandedOff { reason, request } = delegate_once(&w, &d).await else {
                panic!("expected a fallback");
            };
            assert!(
                started.elapsed() < VAULT_DELEGATION_TIMEOUT,
                "no waiting for the timeout"
            );
            assert_eq!(reason, FallbackReason::Failed(error));
            assert!(request.message.contains(text), "{}", request.message);
            assert!(
                request
                    .message
                    .contains("Sign in to https://example.com on this tab yourself")
            );
            assert_eq!(d.calls.load(Ordering::SeqCst), 1, "no retry");
        }
    }
}
