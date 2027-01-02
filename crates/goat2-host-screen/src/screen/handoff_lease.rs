//! The router owns the live holds. A durable card alone never grants access after a restart.
use super::engines::{
    RoutingTabPort,
    chrome_authorizer::{ChromeAction, ChromeInputProvenance},
};
use super::live_frames::BrowserLiveFramesHub;
use super::relay::{TabPort, TabRelay, TabSend};
use crate::chrome_bridge::event_bus::ReconciledEvents;
use crate::direct_cdp::{browser::Browser, tab::TabLifecycleState};
use crate::util::new_id;
use goat2_contracts::screen_relay::{ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason};
use goat2_contracts::{
    BrowserEngine, BrowserTabOwner, EngineBackend, HandoffLocation, HandoffNeed, HandoffTarget,
    HandoffTargetId, HandoffTargetKnown, HandoffTitle, InputSource, RequestHandoff, RequestId,
    RequestKind, RequestOpened, RequestOrigin, ThreadId,
};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use tokio::sync::oneshot;
use tokio::time::{Duration, Instant};

/// Starts the id of every CAPTCHA card.
pub const CARD_ID: &str = "captcha";
pub const WAKE: &str = "The person is done with the CAPTCHA. Observe the tab again before acting.";
pub const TITLE: &str = "Complete the CAPTCHA in this browser tab";
const GONE: &str =
    "This CAPTCHA handoff is no longer current. Dismiss it and observe the tab again.";
const CONTROL: &str = "Release control of this tab before choosing Done.";

pub fn is_captcha(r: &RequestOpened) -> bool {
    r.kind == RequestKind::Handoff
        && r.handoff
            .as_ref()
            .is_some_and(|h| h.need == Some(HandoffNeed::Captcha))
}

/// Returns `true` when `r` is an explicit sign-in / OAuth / 2FA browser handoff eligible for
/// password/OTP disappearance auto-return (strictly excluding CAPTCHA and Payment/Checkout).
pub fn is_signin_handoff(r: &RequestOpened) -> bool {
    if r.kind != RequestKind::Handoff {
        return false;
    }
    let Some(h) = r.handoff.as_ref() else {
        return false;
    };
    match h.need.as_ref() {
        Some(HandoffNeed::AuthWall | HandoffNeed::OAuth | HandoffNeed::TwoFactor) => true,
        Some(HandoffNeed::Unknown(other)) => matches!(
            other.trim().to_ascii_lowercase().as_str(),
            "sign_in" | "signin" | "login" | "mfa" | "otp" | "2fa"
        ),
        _ => false,
    }
}

/// Returns `true` when `r` is an explicit payment / checkout handoff (NEVER auto-returned).
pub fn is_payment_handoff(r: &RequestOpened) -> bool {
    r.kind == RequestKind::Handoff
        && r.handoff
            .as_ref()
            .is_some_and(|h| h.need == Some(HandoffNeed::Payment))
}

/// Extracts the browser `tabId` named by a handoff request, if any.
pub fn handoff_browser_tab_id(r: &RequestOpened) -> Option<&str> {
    match r.handoff.as_ref()?.target {
        HandoffTarget::Known(HandoffTargetKnown::Browser { ref tab_id }) => Some(tab_id.as_str()),
        _ => None,
    }
}

pub(crate) type Route = (u64, BrowserEngine, Option<EngineBackend>, Option<String>);

#[derive(Clone)]
struct Lease {
    thread: ThreadId,
    tab: ScreenTabRef,
    route: Route,
    id: RequestId,
    expires: chrono::DateTime<chrono::Utc>,
}

struct Entry {
    lease: Lease,
    /// The last cell that was refused for it.
    cell: String,
    owner: bool,
    check: Weak<Check>,
    verified: bool,
    opened: Option<oneshot::Sender<()>>,
    refused: bool,
    events: Option<ReconciledEvents>,
}

#[derive(Default)]
pub struct Handoffs {
    entries: Mutex<Vec<Entry>>,
    signin_monitors:
        Mutex<std::collections::HashMap<(ThreadId, RequestId), tokio::task::AbortHandle>>,
}

/// The run and the id of a cell. The run is named here, as a code cell has no [super::claim_run].
pub type CellOf<'a> = (&'a str, &'a str);

tokio::task_local! { static CELL: (Arc<RoutingTabPort>, ThreadId, String, String); }

/// The refusal may be caught in JavaScript. Keep it with the cell until its row is written.
pub async fn scope<F: Future>(
    router: &Arc<RoutingTabPort>,
    thread: &ThreadId,
    (run, cell): CellOf<'_>,
    work: F,
) -> F::Output {
    let of = (
        router.clone(),
        thread.clone(),
        run.to_owned(),
        cell.to_owned(),
    );
    CELL.scope(of, work).await
}

/// Lets go of what this cell holds without a card when the cell is over, also when its caller went away. Nobody could
/// end such a hold.
pub struct ReleaseUnopened(pub Arc<RoutingTabPort>, pub String);

impl Drop for ReleaseUnopened {
    fn drop(&mut self) {
        let mut entries = self.0.handoffs.entries();
        entries.retain(|e| e.cell != self.1 || e.opened.is_some());
    }
}

pub(crate) fn hold(tab: &ScreenTabRef, challenge: bool) -> bool {
    CELL.try_with(|(router, thread, run, cell)| {
        let Some(route) = router.handoff_route(thread, tab) else {
            return false;
        };
        let events = route.3.as_deref().and_then(|p| {
            router
                .chrome_bridge_broker()
                .map(|b| b.subscribe_reconciled(p))
        });
        let owner = challenge
            && router
                .chrome_context(thread, None, ChromeAction::UseClaimedTab)
                .is_some_and(|ctx| {
                    ctx.provenance == ChromeInputProvenance::Owner && *run == ctx.run_id.as_str()
                });
        let mut entries = router.handoffs.entries();
        if let Some(i) = entries
            .iter()
            .position(|e| e.lease.thread == *thread && e.lease.tab.tab_id == tab.tab_id)
        {
            let e = &mut entries[i];
            if e.lease.tab == *tab && e.lease.route == route {
                e.refused = true;
                e.cell = cell.clone();
                return true;
            }
            entries.swap_remove(i);
        }
        if !challenge {
            return false;
        }
        entries.push(Entry {
            lease: Lease {
                thread: thread.clone(),
                tab: tab.clone(),
                route,
                id: RequestId::new(new_id(CARD_ID)),
                expires: chrono::Utc::now() + chrono::Duration::minutes(30),
            },
            cell: cell.clone(),
            owner,
            check: Weak::new(),
            verified: false,
            opened: None,
            refused: true,
            events,
        });
        true
    })
    .unwrap_or(false)
}

impl Handoffs {
    fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now();
        entries.retain(|e| e.lease.expires > now);
        entries
    }

    pub fn cancel_signin_monitor(&self, thread: &ThreadId, request_id: &RequestId) {
        if let Some(handle) = self
            .signin_monitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(thread.clone(), request_id.clone()))
        {
            handle.abort();
        }
    }

    pub fn cancel_signin_monitors_for_thread(&self, thread: &ThreadId) {
        let mut monitors = self
            .signin_monitors
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let keys: Vec<(ThreadId, RequestId)> = monitors
            .keys()
            .filter(|(tid, _)| tid == thread)
            .cloned()
            .collect();
        for key in keys {
            if let Some(handle) = monitors.remove(&key) {
                handle.abort();
            }
        }
    }

    // The extension can detach its idle debugger. A claim of the same physical tab must still wait.
    pub fn claim_blocked(&self, engine: &BrowserEngine, id: &str, wanted: Option<&str>) -> bool {
        use super::engines::chrome::parse_external_tab_id as number;
        self.entries().iter().any(|e| {
            let (_, bound, _, held) = &e.lease.route;
            let tab = e.lease.tab.tab_id.as_str();
            engine == bound
                && (tab == id
                    || (*engine == BrowserEngine::Chrome
                        && number(id).is_some()
                        && number(tab) == number(id)
                        && held.as_deref() == wanted))
        })
    }

    pub(crate) fn blocks(&self, tab: &ScreenTabRef) -> bool {
        super::tabs::ACTING
            .try_with(|acting| *acting)
            .unwrap_or(false)
            && self
                .entries()
                .iter()
                .any(|e| e.lease.tab.thread_id == tab.thread_id && e.lease.tab.tab_id == tab.tab_id)
    }

    pub(crate) fn closed(&self, tab: &ScreenTabRef) {
        self.entries().retain(|e| e.lease.tab != *tab);
    }

    pub fn resolved(&self, thread: &ThreadId, id: &RequestId) {
        self.cancel_signin_monitor(thread, id);
        let mut entries = self.entries();
        if let Some(i) = entries
            .iter()
            .position(|e| &e.lease.thread == thread && &e.lease.id == id)
            && let Some(tx) = entries.swap_remove(i).opened
        {
            let _ = tx.send(());
        }
    }

    pub fn pending(&self, thread: &ThreadId, cell: &str) -> Vec<Card> {
        let mut entries = self.entries();
        let mut cards = Vec::new();
        entries.retain_mut(|e| {
            let lease = &e.lease;
            if &lease.thread == thread && e.cell == cell && std::mem::take(&mut e.refused) {
                let Ok(request) = lease.request() else {
                    return false;
                };
                let watch = e.opened.is_none().then(|| {
                    let (tx, rx) = oneshot::channel();
                    e.opened = Some(tx);
                    rx
                });
                cards.push(Card {
                    request,
                    lease: lease.clone(),
                    watch,
                    events: e.events.take(),
                });
            }
            true
        });
        cards
    }
}

pub struct Card {
    pub request: RequestOpened,
    lease: Lease,
    events: Option<ReconciledEvents>,
    pub watch: Option<oneshot::Receiver<()>>,
}

impl Card {
    /// A replacement, a close in a cell or a close in the person's browser ends the same card.
    pub async fn ended(self, relay: &TabRelay) -> bool {
        let Some(mut end) = self.watch else {
            return false;
        };
        let lease = self.lease;
        let tab = &lease.tab;
        if let (_, BrowserEngine::Chrome, _, Some(profile)) = &lease.route
            && let Some(mut events) = self.events
            && let Some(id) = super::engines::chrome::parse_external_tab_id(tab.tab_id.as_str())
        {
            use crate::chrome_bridge::broker::ChromeBridgeEvent::TabRemoved;
            use crate::chrome_bridge::event_bus::BridgeDelivery;
            let removed = |event: &_| matches!(event, TabRemoved { profile_key, tab_id } if profile_key == profile && *tab_id == id);
            loop {
                tokio::select! {
                    result = &mut end => return result.is_err(),
                    event = events.next() => match event {
                        Some(BridgeDelivery::Event(e)) if !removed(&e) => continue,
                        Some(BridgeDelivery::Gap { replay, .. }) if !replay.iter().any(removed) => continue,
                        _ => return true,
                    }
                }
            }
        }
        loop {
            let (owners, mut changes) = relay.watch_owners(&lease.thread);
            if !owners.iter().any(|o| o.tab_ref == *tab) {
                return true;
            }
            tokio::select! {
                result = &mut end => return result.is_err(),
                _ = changes.recv() => continue,
            }
        }
    }
}

impl Lease {
    fn request(&self) -> Result<RequestOpened, &'static str> {
        let tab_id = HandoffTargetId::parse(self.tab.tab_id.as_str())?;
        Ok(RequestOpened {
            origin: Some(RequestOrigin::Agent),
            expires_at: Some(self.expires.to_rfc3339()),
            handoff: Some(RequestHandoff {
                target: HandoffTarget::Known(HandoffTargetKnown::Browser { tab_id }),
                title: HandoffTitle::parse(TITLE)?,
                location: HandoffLocation::parse("The agent's browser tab")?,
                need: Some(HandoffNeed::Captcha),
            }),
            ..RequestOpened::new(self.id.clone(), None, RequestKind::Handoff, TITLE.into())
        })
    }

    fn current(
        &self,
        check: Option<&Check>,
        router: &RoutingTabPort,
        relay: &TabRelay,
        frames: &BrowserLiveFramesHub,
    ) -> Result<(), &'static str> {
        let route = &self.route;
        if router.handoff_route(&self.thread, &self.tab).as_ref() != Some(route) {
            return Err("The browser route changed.");
        }
        if frames.is_human_takeover(&self.thread, self.tab.tab_id.as_str()) {
            return Err(CONTROL);
        }
        if let Some(check) = check
            && (route.1 == BrowserEngine::Chrome || check.seen.get().is_some())
        {
            use TabLifecycleState::{Attached, DetachedIdle};
            let (browser, page) = check.seen.get().ok_or(GONE)?;
            let (free, now) = browser
                .upgrade()
                .and_then(|browser| {
                    browser.with_tab(self.tab.tab_id.as_str(), |t| {
                        let free = !t.live.active
                            && matches!(t.lifecycle_state, Attached | DetachedIdle)
                            && t.tab_ref() == serde_json::json!(self.tab);
                        (free, t.page())
                    })
                })
                .ok_or(GONE)?;
            if !free {
                return Err(CONTROL);
            }
            // The tab keeps its ref when it shows another page, and nobody looked at that one.
            if now != *page {
                return Err("The page changed during the check. Choose Done again.");
            }
        }
        if route.1 == BrowserEngine::Builtin {
            let (owners, _) = relay.watch_owners(&self.thread);
            let owner = owners
                .iter()
                .find(|o| o.tab_ref == self.tab && !o.closed)
                .ok_or("The original tab is no longer open.")?;
            if route.2 == Some(EngineBackend::Desktop) && owner.owner != BrowserTabOwner::Agent {
                return Err(CONTROL);
            }
        }
        Ok(())
    }
}

// Only the command keeps a strong reference. Cancelling it frees the next read.
pub struct Check {
    proof: String,
    /// The browser that answered, and the page it read. The Desktop engine has neither.
    pub(crate) seen: OnceLock<(Weak<Browser>, (u64, u64))>,
}
tokio::task_local! { pub(crate) static READING: Arc<Check>; }

impl Check {
    pub fn proof(&self) -> String {
        self.proof.clone()
    }
}

impl RoutingTabPort {
    pub async fn verify_accept(
        &self,
        thread: &ThreadId,
        request: &RequestOpened,
        person: bool,
        relay: &TabRelay,
        frames: &BrowserLiveFramesHub,
    ) -> Result<Arc<Check>, &'static str> {
        if !person {
            return Err("Only the local app or a paired phone can accept a CAPTCHA handoff.");
        }
        let check = Arc::new(Check {
            proof: new_id("done"),
            seen: OnceLock::new(),
        });
        let lease = {
            let mut entries = self.handoffs.entries();
            let e = entries
                .iter_mut()
                .find(|e| {
                    &e.lease.thread == thread
                        && e.lease.id == request.request_id
                        && e.opened.is_some()
                })
                .ok_or(GONE)?;
            if e.check.upgrade().is_some() {
                return Err("This handoff is already being checked.");
            }
            e.check = Arc::downgrade(&check);
            e.verified = false;
            e.lease.clone()
        };
        lease.current(None, self, relay, frames)?;
        let until = Instant::now() + Duration::from_secs(5);
        let read = self.read_handoff(thread, &lease.tab, &lease.route, until);
        match tokio::time::timeout_at(until, READING.scope(check.clone(), read)).await {
            Ok(TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref,
                value: Some(value),
                ..
            })) => {
                let page = value.as_value();
                // Observe returns the tab inside the page. Reject any contradictory outer ref too.
                if tab_ref.is_some_and(|t| t != lease.tab)
                    || page["ref"] != serde_json::json!(lease.tab)
                {
                    return Err("The browser did not confirm the original tab.");
                }
                if page["challenge"] != false || !super::tabs::clear_address(page) {
                    return Err("The browser could not confirm that the CAPTCHA is gone.");
                }
            }
            Ok(TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UserInControl,
                ..
            })) => return Err(CONTROL),
            Ok(TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::TabClosed,
                ..
            })) => {
                self.handoffs.entries().retain(|e| e.lease.id != lease.id);
                return Err("The tab closed.");
            }
            _ => return Err("The browser did not answer the page read."),
        }
        let mut entries = self.handoffs.entries();
        let e = entries
            .iter_mut()
            .find(|e| e.lease.id == lease.id)
            .ok_or(GONE)?;
        e.lease.current(Some(&check), self, relay, frames)?;
        e.verified = true;
        Ok(check)
    }

    pub fn checked(
        &self,
        thread: &ThreadId,
        request: &RequestOpened,
        proof: Option<&str>,
        relay: &TabRelay,
        frames: &BrowserLiveFramesHub,
    ) -> Result<InputSource, &'static str> {
        let proof = proof.ok_or("Choose Done in the local app or on a paired phone.")?;
        let mut entries = self.handoffs.entries();
        let e = entries
            .iter_mut()
            .find(|e| e.verified && e.lease.thread == *thread && e.lease.id == request.request_id)
            .ok_or(GONE)?;
        let check = e.check.upgrade().filter(|c| c.proof == proof).ok_or(GONE)?;
        e.lease.current(Some(&check), self, relay, frames)?;
        e.verified = false;
        Ok(if e.owner {
            InputSource::User
        } else {
            InputSource::System
        })
    }

    /// Coordinates turn-less co-browsing state when a person takes over a handoff request.
    pub fn on_handoff_takeover(
        self: &Arc<Self>,
        thread: &ThreadId,
        request_id: &RequestId,
        request: &RequestOpened,
        frames: &Arc<BrowserLiveFramesHub>,
    ) {
        let Some(tab_id) = handoff_browser_tab_id(request) else {
            return;
        };
        if is_payment_handoff(request) {
            if let Some(cobrowsing) = self.cobrowsing() {
                cobrowsing.record_human_input(
                    thread,
                    tab_id,
                    super::cobrowsing::HumanInputEvent::ExplicitTakeover {
                        signin_handover: false,
                        checkout_locked: true,
                    },
                );
            }
        } else if is_signin_handoff(request) {
            self.start_signin_auto_return(thread, request_id, tab_id, frames);
        } else if let Some(cobrowsing) = self.cobrowsing() {
            cobrowsing.record_human_input(
                thread,
                tab_id,
                super::cobrowsing::HumanInputEvent::ExplicitTakeover {
                    signin_handover: false,
                    checkout_locked: false,
                },
            );
        }
    }

    /// Releases handoff monitors and non-CAPTCHA browser handoff holds when an explicit handoff
    /// request resolves; permission/approval button clicks never yield co-browsing control.
    pub fn on_handoff_resolved(
        &self,
        thread: &ThreadId,
        request_id: &RequestId,
        request: Option<&RequestOpened>,
        answered: &goat2_contracts::RequestOutcome,
        frames: &Arc<BrowserLiveFramesHub>,
    ) {
        let Some(r) = request.filter(|r| r.kind == goat2_contracts::RequestKind::Handoff) else {
            return;
        };
        self.handoffs.cancel_signin_monitor(thread, request_id);
        if let Some(tab_id) = handoff_browser_tab_id(r) {
            if *answered == goat2_contracts::RequestOutcome::Accept && !is_captcha(r) {
                frames.yield_tab_control(thread, tab_id);
            } else if let Some(cobrowsing) = self.cobrowsing()
                && let Some((turn, until)) = cobrowsing.clear_explicit_handover(thread, tab_id)
            {
                let delay = until.saturating_sub(cobrowsing.now_ms()).max(50);
                frames.control_schedule_decay(
                    (thread.as_str().to_owned(), tab_id.to_owned()),
                    thread.clone(),
                    tab_id.to_owned(),
                    delay,
                    turn,
                    until,
                );
            }
        }
    }

    /// Immediately yields browser co-browsing control when the user sends a new chat message to
    /// the owning thread.
    pub fn on_user_chat_sent(&self, thread: &ThreadId, frames: &Arc<BrowserLiveFramesHub>) {
        self.handoffs.cancel_signin_monitors_for_thread(thread);
        frames.yield_thread_control(thread);
    }

    /// Arms turn-less sign-in/2FA handover auto-return polling for `(thread, request, tab_id)`.
    /// Polls the tab for password/OTP/localized verification-code fields and auto-returns control
    /// once all sign-in/2FA fields disappear for >= 3s after user action. Checkout, payment, and
    /// order-review pages are strictly excluded and NEVER auto-return.
    pub fn start_signin_auto_return(
        self: &Arc<Self>,
        thread: &ThreadId,
        request_id: &RequestId,
        tab_id: &str,
        frames: &Arc<BrowserLiveFramesHub>,
    ) {
        let Some(cobrowsing) = self.cobrowsing() else {
            return;
        };
        cobrowsing.record_human_input(
            thread,
            tab_id,
            super::cobrowsing::HumanInputEvent::ExplicitTakeover {
                signin_handover: true,
                checkout_locked: false,
            },
        );
        self.handoffs.cancel_signin_monitor(thread, request_id);
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let router = Arc::clone(self);
        let frames = Arc::clone(frames);
        let thread_owned = thread.clone();
        let req_owned = request_id.clone();
        let tab_owned = tab_id.to_owned();
        let handle = runtime.spawn(async move {
            const POLL_INTERVAL: Duration = Duration::from_millis(500);
            const MAX_MONITOR_TTL: Duration = Duration::from_secs(30 * 60);
            let expires_at = Instant::now() + MAX_MONITOR_TTL;
            loop {
                tokio::time::sleep(POLL_INTERVAL).await;
                if Instant::now() >= expires_at {
                    break;
                }
                let Some(cobrowsing) = router.cobrowsing() else {
                    break;
                };
                let snap = cobrowsing.snapshot(&thread_owned, &tab_owned);
                if !snap.in_use || !snap.explicit_signin_handover {
                    break;
                }
                let Some(tab_ref) = frames
                    .port()
                    .resolve_live_tab(&thread_owned, Some(tab_owned.as_str()))
                else {
                    break;
                };
                let Some(route) = router.handoff_route(&thread_owned, &tab_ref) else {
                    continue;
                };
                let until = Instant::now() + Duration::from_secs(3);
                let sent = router
                    .read_handoff(&thread_owned, &tab_ref, &route, until)
                    .await;
                let TabSend::Answered(ScreenTabOutcome::Ok {
                    value: Some(value), ..
                }) = sent
                else {
                    continue;
                };
                let page = value.as_value();
                let url = page.get("url").and_then(serde_json::Value::as_str);
                match cobrowsing.poll_signin_return(&thread_owned, &tab_owned, url, page) {
                    super::cobrowsing::LoginPollOutcome::AutoReturned => {
                        frames.yield_tab_control(&thread_owned, tab_ref.tab_id.as_str());
                        break;
                    }
                    super::cobrowsing::LoginPollOutcome::NotArmed => break,
                    super::cobrowsing::LoginPollOutcome::BlockedCheckout
                    | super::cobrowsing::LoginPollOutcome::WaitingForUserAction
                    | super::cobrowsing::LoginPollOutcome::WaitingForSigninFields
                    | super::cobrowsing::LoginPollOutcome::WaitingForOpenHold
                    | super::cobrowsing::LoginPollOutcome::FieldsStillPresent
                    | super::cobrowsing::LoginPollOutcome::ClearingCountdown { .. } => {}
                }
            }
            router
                .handoffs
                .signin_monitors
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(thread_owned, req_owned));
        });
        self.handoffs
            .signin_monitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((thread.clone(), request_id.clone()), handle.abort_handle());
    }
}

#[cfg(test)]
#[tokio::test]
async fn captcha_claim_expires_and_a_closed_tab_ends_the_card_before_the_watcher_runs() {
    use super::{engines::EngineSelection, headless_browser::FallbackTabPort, relay::fake::tab};
    let relay = Arc::new(TabRelay::with_credential(super::relay::new_credential()));
    relay.set_environment("env".into());
    let thread = ThreadId::new("t");
    let (older, tab) = (tab("env:t", "tab", 1), tab("env:t", "tab", 2));
    let borrowed = super::relay::fake::tab("env:t", "borrowed", 1);
    let reply = borrowed.clone();
    let _desk = super::relay::fake::FakeDesktop::attach(&relay, move |_| {
        Some(serde_json::from_value(serde_json::json!({"kind":"ok","tabRef":reply})).unwrap())
    });
    let builtin = Arc::new(FallbackTabPort::new(relay.clone(), None));
    let port = RoutingTabPort::new(builtin, vec![], EngineSelection::Default, "test");
    let port = Arc::new(port);
    let borrow =
        serde_json::json!({"op":"claim_external_tab","engine":"builtin","tabId":"borrowed"});
    let borrow = serde_json::from_value(borrow).unwrap();
    let send = port.send(&thread, borrow, Instant::now() + Duration::from_secs(5));
    let sent = super::claim_run::scope("run", send).await;
    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));
    let held = |tab, seen| scope(&port, &thread, ("run", "a"), async move { hold(tab, seen) });
    assert!(!held(&borrowed, true).await);
    assert!(port.handoffs.pending(&thread, "a").is_empty());
    relay.headless_opened(&older);
    assert!(held(&older, true).await);
    relay.headless_opened(&tab);
    // Nobody saw a CAPTCHA in the tab that took its place.
    assert!(!held(&tab, false).await);
    assert!(held(&tab, true).await);
    // Another cell of the thread neither takes the hold nor lets go of it.
    assert!(port.handoffs.pending(&thread, "b").is_empty());
    drop(ReleaseUnopened(port.clone(), "b".into()));
    let card = port.handoffs.pending(&thread, "a").pop().unwrap();
    drop(ReleaseUnopened(port.clone(), "a".into()));
    relay.tab_closed(&tab, true);
    let ended = futures_util::FutureExt::now_or_never(card.ended(&relay));
    let holds = &port.handoffs;
    let blocked = || holds.claim_blocked(&BrowserEngine::Builtin, "tab", None);
    assert!(blocked());
    port.handoffs.entries()[0].lease.expires = chrono::Utc::now();
    assert_eq!((ended, blocked()), (Some(true), false));
}
