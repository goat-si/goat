//! Bot work ledger (Wave 3 S3b): what each bot delegated, so the host can supervise it.
//!
//! One entry per piece of delegated work, keyed by `(bot_id, work_key)`: the worker thread once
//! it exists, the machine it runs on, when it started and when it last made progress. Every
//! decision takes the time as an argument (`now_ms`), so a test drives it with a fake clock and
//! gets the same answer every run.
//!
//! - **Lanes**: every admitted piece of work starts at once and holds a lane (its entry) until it
//!   ends, is stopped or is abandoned. The ledger does not limit how many a bot holds. Work that
//!   an earlier version left waiting for a lane starts with the first watchdog round
//!   ([super::watchdog::release_queued]). Work here that gets no worker within the stall window
//!   leaves the ledger ([super::watchdog::expire_unstarted]).
//! - **STOPPED_AGAIN**: when the person stops a piece of work, its key is blocked for 24 hours.
//!   A bot's retry or a routine asking for the same key gets `StoppedAgain { until_ms }`. Only
//!   the person's explicit resume (`origin: Person, resume: true`, or [WorkLedger::resume])
//!   lifts it early.
//! - **JOINED_NOTE**: a request for a key that is already starting or running starts nothing; it
//!   returns `JoinedNote { existing_thread_id }` so the caller adds its text to that work.
//! - **Runaway fan-out**: more than `fanout_limit` new pieces of work inside `fanout_window_ms`
//!   pauses the bot's automatic delegation for `fanout_pause_ms` (the person's own requests
//!   still pass). [super::watchdog::scan] reports it once.
//!
//! GOAT 1 has no work ledger: its channel tasks (`apps/server/src/channels/ChannelChildWork.ts`
//! @ 916b5ccc1b2) start every child at once and its only cap is the per-parent lane budget
//! (`goatclaw/PermissionProfiles.ts:237-240`, GOAT 2 `core::DEFAULT_MAX_CHILDREN_PER_PARENT`),
//! which refuses a start past it. The ledger is stored in `<dataDir>/bot-work-ledger.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use goat2_contracts::{BotId, ThreadId};

use crate::bot::HostBots as _;
use crate::core::Host;

/// The ledger's pure state machine lives in goat2-host-ports; its items keep this path.
pub use goat2_host_ports::bot::work_ledger::*;

mod safety;
use safety::SafetyClaim;
pub(crate) use safety::observe_person_resume;

// --- On the host -----------------------------------------------------------------------------

/// The ledger in memory ([super::BotState]), read from disk on first use.
#[derive(Debug, Default)]
pub struct Book {
    loaded: bool,
    /// Changed since the last write (progress clocks are written on the next tick).
    pub(crate) dirty: bool,
    pub(crate) ledger: WorkLedger,
    /// Workers whose start is under way in this process ([LaneHold]); not stored.
    pub starting: BTreeMap<ThreadId, u32>,
    /// Local starts under way in this process, by request ([LaneHold]); not stored. The supervisor
    /// never gives up work whose call may still make its worker ([expire_unstarted]).
    pub(crate) local_starting: BTreeMap<String, u32>,
    /// Remote starts under way in this process, by request ([RemoteLaneHold]); not stored.
    pub(crate) remote_starting: BTreeMap<String, u32>,
    /// Starts the switch-off safety gate let through, under way in this process ([safety]);
    /// not stored.
    pub(crate) safety: goat2_host_ports::bot::dispatch_safety::InflightClaims,
}

pub fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

/// The host's ledger (loaded on first use), for a caller that may change it: the watchdog
/// supervisor is woken to arm its tick again if the ledger then holds work (Perf-R8; every
/// change goes through here: admissions, remote ones included, binds, ends, stops).
fn book(host: &Host) -> std::sync::MutexGuard<'_, Book> {
    let book = book_quiet(host);
    // The supervisor re-checks after this guard is released (it takes the same lock).
    host.bot_services().work_wake.notify_one();
    book
}

/// [book] without waking the supervisor (what the supervisor itself reads after a wake). A
/// ledger file that cannot be read is kept aside as `bot-work-ledger.json.bad` and the ledger
/// starts empty.
fn book_quiet(host: &Host) -> std::sync::MutexGuard<'_, Book> {
    let mut book = host
        .bot_services()
        .work
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !book.loaded {
        book.loaded = true;
        let file = path(host);
        match WorkLedger::load(&file) {
            Ok(ledger) => book.ledger = ledger,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::work_ledger", %err, "bot work ledger unreadable, starting empty");
                let _ = std::fs::rename(&file, file.with_extension("json.bad"));
            }
        }
    }
    book
}

pub fn with<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> T {
    f(&mut book(host).ledger)
}

/// Whether the supervisor's tick has anything to do: delegated work in flight, a stop record to
/// prune, a notice to deliver, a catch-up to retry, or progress clocks not yet written. Reads the
/// ledger without waking the supervisor (it is what the supervisor calls after a wake).
pub(crate) fn has_work(host: &Host) -> bool {
    let book = book_quiet(host);
    let l = &book.ledger;
    book.dirty
        || l.catch_up_retry
        || !l.entries.is_empty()
        || !l.stops.is_empty()
        || !l.outbox.is_empty()
}

/// Write the host's ledger now.
pub fn save(host: &Host) -> std::io::Result<()> {
    let file = path(host);
    let mut book = host
        .bot_services()
        .work
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !book.loaded {
        return Ok(());
    }
    book.ledger.save(&file)?;
    book.dirty = false;
    Ok(())
}

/// Change the ledger and write it at once (decisions must survive a restart). All or nothing:
/// the change is made on a copy, and the copy replaces the ledger only once it is on disk, so a
/// failed write leaves no decision behind (no lane reserved for a request that got an error).
pub fn change<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> std::io::Result<T> {
    let mut book = book(host);
    let mut next = book.ledger.clone();
    let out = f(&mut next);
    next.save(&path(host))?;
    book.ledger = next;
    book.dirty = false;
    Ok(out)
}

/// Host integration point for a bot's delegation (the bot's `task.create` / `thread.start`
/// path): decide a request against the host's ledger and keep the decision on disk.
pub fn admit(host: &Host, req: WorkRequest, now_ms: i64) -> std::io::Result<Admission> {
    change(host, |l| l.request(req, now_ms))
}

/// The worker for an admitted piece of work exists.
pub fn bind(
    host: &Host,
    bot: &BotId,
    work_key: &str,
    thread: &ThreadId,
    now_ms: i64,
) -> std::io::Result<bool> {
    change(host, |l| l.bind(bot, work_key, thread, now_ms))
}

/// An admitted piece of work could not start: it leaves the ledger.
pub fn abandon(host: &Host, bot: &BotId, work_key: &str) -> std::io::Result<()> {
    change(host, |l| {
        l.abandon(bot, work_key);
    })
}

/// The person stopped a bot's work (24-hour STOPPED_AGAIN block).
pub fn stop(host: &Host, bot: &BotId, work_key: &str, now_ms: i64) -> std::io::Result<()> {
    change(host, |l| {
        l.stop_by_person(bot, work_key, None, now_ms);
    })
}

/// The person resumed work they stopped.
pub fn resume(host: &Host, bot: &BotId, work_key: &str) -> std::io::Result<bool> {
    let now = super::watchdog::now_ms();
    change(host, |l| l.resume_at(bot, work_key, now))
}

/// [change] for a decision that must not be lost (a lane freed, a worker bound): when the file
/// cannot be written the decision stays in memory and the next tick writes it.
fn change_or_later<T>(host: &Host, f: impl FnOnce(&mut WorkLedger) -> T) -> T {
    let mut book = book(host);
    let out = f(&mut book.ledger);
    match book.ledger.save(&path(host)) {
        Ok(()) => book.dirty = false,
        Err(err) => {
            tracing::warn!(target: "goat2_host_core::bot::work_ledger", %err, "bot work ledger not written; the next tick writes it");
            book.dirty = true;
        }
    }
    out
}

/// Tests: hosts (by data dir) whose bot delegation goes through the ledger without the switch.
#[cfg(any(test, feature = "test-support"))]
pub static ADMISSION_ON: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::LazyLock::new(Default::default);

/// Whether a bot's local child starts go through the ledger: only with the watchdog's switch
/// ([crate::core::HostOptions::bot_watchdog], `GOAT2_BOT_WATCHDOG`, on unless set to 0, false,
/// off or no), whose supervisor frees the lanes they hold.
pub(crate) fn admission_on(host: &Host) -> bool {
    host.options().bot_watchdog || admission_on_in_test(host)
}

#[cfg(any(test, feature = "test-support"))]
fn admission_on_in_test(host: &Host) -> bool {
    ADMISSION_ON
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&host.options().data_dir)
}

#[cfg(not(any(test, feature = "test-support")))]
fn admission_on_in_test(_host: &Host) -> bool {
    false
}

/// A lane of the bot's ledger held by one local child start ([admit_child_start]). Dropped
/// before its worker exists (a refusal or an error before [LaneHold::bind]: nothing was made),
/// it frees the lane. Once bound the worker is marked as starting ([starting]: the supervisor
/// never releases it, [super::watchdog]) until the start settles:
/// - [LaneHold::started]: the worker accepted its task; the lane is its own.
/// - [LaneHold::failed], or dropped before [LaneHold::sending] (a call cancelled before its task
///   went): nothing reaches the worker from this start; the lane is freed.
/// - dropped after [LaneHold::sending] (cancelled while the task was under way, outcome unknown,
///   GOAT 1 `ChannelChildWork.ts` markUnknown): the task may be queued for the worker. The lane
///   stays held until the worker answered a later message (its queue drained,
///   [drain_then_settle]); then it is freed only if the worker accepted no input.
///
/// A lane is freed only while no other start of the same worker is under way. A replayed child
/// that already holds its lane gets a hold that is not `admitted`: it only marks its start.
pub struct LaneHold {
    host: Host,
    bot: BotId,
    request_id: String,
    child: Option<ThreadId>,
    admitted: bool,
    sending: bool,
    settled: bool,
    /// The switch-off safety gate's claim on the work's key ([safety]), released when the start
    /// settles.
    claim: Option<SafetyClaim>,
}

impl Book {
    fn mark(&mut self, child: &ThreadId) {
        *self.starting.entry(child.clone()).or_default() += 1;
    }

    fn unmark(&mut self, child: &ThreadId) {
        if let Some(n) = self.starting.get_mut(child) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.starting.remove(child);
            }
        }
    }

    fn unmark_local(&mut self, request_id: &str) {
        if let Some(n) = self.local_starting.get_mut(request_id) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.local_starting.remove(request_id);
            }
        }
    }

    fn write(&mut self, host: &Host) {
        match self.ledger.save(&path(host)) {
            Ok(()) => self.dirty = false,
            Err(err) => {
                tracing::warn!(target: "goat2_host_core::bot::work_ledger", %err, "bot work ledger not written; the next tick writes it");
                self.dirty = true;
            }
        }
    }
}

/// Whether a start of `child` is under way in this process ([LaneHold]).
#[cfg(any(test, feature = "test-support"))]
pub fn starting(host: &Host, child: &ThreadId) -> bool {
    book(host).starting.contains_key(child)
}

/// Settle one start of `child`, under the ledger's lock: an `admitted` lane is freed when no
/// other start of the worker is under way, its entry is still live with no run seen and
/// `free()` (read now, inside the lock) holds. The start's mark goes either way.
fn settle_start(host: &Host, child: &ThreadId, admitted: bool, free: impl FnOnce() -> bool) {
    let mut book = book(host);
    let alone = book.starting.get(child).copied().unwrap_or(0) <= 1;
    let unstarted = book
        .ledger
        .entry_for_thread(child)
        .is_some_and(|e| e.state == WorkState::Running && e.run.is_none());
    if admitted && alone && unstarted && free() {
        book.ledger.ended(child, true, super::watchdog::now_ms());
        book.write(host);
    }
    book.unmark(child);
    let last = !book.starting.contains_key(child);
    drop(book);
    if last {
        super::watchdog::dismiss::release_terminal_preparation(host, child);
    }
}

pub(super) fn live_local_entry(host: &Host, thread: &ThreadId) -> Option<WorkEntry> {
    book(host)
        .ledger
        .entry_for_thread(thread)
        .filter(|e| e.remote.is_none() && e.state == WorkState::Running)
        .cloned()
}

pub(super) fn commit_dismiss_if_unchanged(
    host: &Host,
    entry: &WorkEntry,
    expected_seq: u64,
    now: i64,
) -> bool {
    let Some(thread) = entry.thread_id.as_ref() else {
        return false;
    };
    let mut book = book(host);
    if book.starting.contains_key(thread)
        || book.ledger.entry_for_thread(thread) != Some(entry)
        || host
            .store()
            .card(thread)
            .is_none_or(|current| current.applied_seq != expected_seq)
    {
        return false;
    }
    book.ledger.dismissed(thread, now);
    book.write(host);
    true
}

/// A start dropped while its task was under way: once `child` answered a later message every
/// message queued before it was handled (an actor takes its messages in order). If the worker
/// then has no accepted input, its task never went and an admitted lane is freed; otherwise the
/// worker runs and its run's end frees the lane. Either way the start is settled.
fn drain_then_settle(host: &Host, child: ThreadId, admitted: bool) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        let mut book = book(host);
        book.unmark(&child);
        let last = !book.starting.contains_key(&child);
        drop(book);
        if last {
            super::watchdog::dismiss::release_terminal_preparation(host, &child);
        }
        return;
    };
    let host2 = host.clone();
    let task = runtime.spawn(async move {
        let _ = crate::core::commands::ask(&host2, &child, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await;
        settle_start(&host2, &child, admitted, || {
            host2
                .store()
                .fold(&child)
                .is_none_or(|f| f.counters.inputs == 0)
        });
    });
    host.track(&task);
}

impl LaneHold {
    /// The worker exists (made, not yet sent its task).
    pub fn bind(&mut self, child: &ThreadId) {
        let mut book = book(&self.host);
        book.mark(child);
        if let Some(claim) = &self.claim {
            claim.bind(&mut book, child);
        }
        if self.admitted {
            let now = super::watchdog::now_ms();
            book.ledger
                .bind_request(&self.bot, &self.request_id, child, now);
            book.write(&self.host);
        }
        self.child = Some(child.clone());
    }

    /// The worker's task is about to be queued for it: from here a cancelled call leaves the
    /// outcome unknown.
    pub fn sending(&mut self) {
        self.sending = true;
    }

    /// The worker accepted its task: the lane is its own.
    pub fn started(mut self) {
        self.settled = true;
        safety::release(&self.host, self.claim.take());
        if let Some(child) = &self.child {
            settle_start(&self.host, child, self.admitted, || false);
        }
    }

    /// The start failed for certain (the worker, if made, never got its task or refused it):
    /// an admitted lane is freed.
    pub fn failed(mut self) {
        self.settled = true;
        safety::release(&self.host, self.claim.take());
        self.release();
    }

    fn release(&self) {
        match &self.child {
            Some(child) => settle_start(&self.host, child, self.admitted, || true),
            None if self.admitted => {
                let (bot, request_id) = (&self.bot, self.request_id.as_str());
                change_or_later(&self.host, |l| l.abandon_request(bot, request_id));
            }
            None => {}
        }
    }
}

impl Drop for LaneHold {
    fn drop(&mut self) {
        safety::release(&self.host, self.claim.take());
        if !self.settled {
            match self.child.clone() {
                Some(child) if self.sending => {
                    tracing::debug!(target: "goat2_host_core::bot::work_ledger", %child, "bot worker start cancelled while its task was under way; its lane waits for the worker's queue");
                    drain_then_settle(&self.host, child, self.admitted);
                }
                _ => self.release(),
            }
        }
        if self.admitted {
            book(&self.host).unmark_local(&self.request_id);
        }
    }
}

/// The bot whose thread `caller_thread` is and the durable key of its request, when its
/// delegation goes through the ledger (switch on, a live bot's thread).
fn ledger_caller(
    host: &Host,
    caller_thread: &ThreadId,
    client_request_id: Option<&str>,
) -> Option<(BotId, String)> {
    if !admission_on(host) {
        return None;
    }
    bot_caller(host, caller_thread, client_request_id)
}

/// The live bot whose thread `caller_thread` is and the durable key of its request.
fn bot_caller(
    host: &Host,
    caller_thread: &ThreadId,
    client_request_id: Option<&str>,
) -> Option<(BotId, String)> {
    let bot =
        super::registry::bot_of_thread(host, caller_thread).filter(|b| b.archived_at.is_none())?;
    let request_id = client_request_id.map_or_else(
        || crate::util::new_id("req"),
        |key| format!("key:{caller_thread}:{key}"),
    );
    Some((bot.bot_id, request_id))
}

/// The ledger's decision for one delegation of `bot` (request `request_id`), on this machine
/// or on `remote_host`: `Ok(true)` holds a lane for it, `Ok(false)` (remote only) passes it
/// through without one (a keyed retry of work whose worker is known or whose result already
/// came: the peer answers it from its own record), `Err(answer)` starts nothing.
///
/// For remote work everything happens under one lock of the ledger: this call is counted as
/// under way ([Book::remote_starting]) before the decision reads which starts are under way, so
/// no other call can take over a start this one is about to use, and a call that ends without a
/// lane gives its count back in the same lock ([Book::give_up_remote]).
fn decide(
    host: &Host,
    bot: &BotId,
    request_id: &str,
    title: &str,
    task: &str,
    remote_host: Option<&str>,
) -> Result<bool, Box<crate::api::SurfaceResult>> {
    use crate::api::{ErrorCode, SurfaceResult};
    let req = WorkRequest {
        bot_id: bot.clone(),
        work_key: title.to_owned(),
        target_machine: remote_host.map(str::to_owned),
        task: task.to_owned(),
        origin: WorkOrigin::Bot,
        resume: false,
        request_id: Some(request_id.to_owned()),
        remote: remote_host.is_some(),
    };
    let now = super::watchdog::now_ms();
    let remote = remote_host.is_some();
    let key = normalize_work_key(title);
    // Snapshot entries first; potentially paged log reads happen without the ledger lock.
    let over = super::watchdog::dismiss::dismissed_candidates(host, bot, &key, request_id);
    let mut dismissed = false;
    let (admission, existing_host) = {
        let mut book = book(host);
        if remote
            && (book.ledger.remote_request_bound(bot, request_id)
                || book.ledger.remote_request_settled(request_id))
        {
            return Ok(false);
        }
        if remote {
            book.mark_remote(request_id);
        }
        // Remote starts a call here still holds are never presumed lost
        // ([WorkLedger::request_with]).
        let flying: std::collections::BTreeSet<String> =
            book.remote_starting.keys().cloned().collect();
        let mut next = book.ledger.clone();
        for (entry, seq) in over {
            let Some(thread) = entry.thread_id.as_ref() else {
                continue;
            };
            if !book.starting.contains_key(thread)
                && next.entry_for_thread(thread) == Some(&entry)
                && host
                    .store()
                    .card(thread)
                    .is_some_and(|card| card.applied_seq == seq)
            {
                next.dismissed(thread, now);
                dismissed = true;
            }
        }
        let admission = next.request_with(req, now, |id| flying.contains(id));
        if let Err(err) = next.save(&path(host)) {
            if remote {
                book.give_up_remote(host, bot, request_id);
            }
            return Err(Box::new(SurfaceResult::err(
                ErrorCode::Unavailable,
                "work_ledger_unavailable",
                format!("the bot work ledger could not be written; nothing started: {err}"),
                true,
            )));
        }
        book.ledger = next;
        book.dirty = false;
        if remote && !matches!(admission, Admission::Start { .. }) {
            book.give_up_remote(host, bot, request_id);
        }
        if !remote && matches!(admission, Admission::Start { .. }) {
            // Its [LaneHold] gives this back.
            *book
                .local_starting
                .entry(request_id.to_owned())
                .or_default() += 1;
        }
        let existing_host = match &admission {
            Admission::JoinedNote {
                existing_thread_id: Some(t),
            } => book.ledger.remote_host_of(t),
            _ => None,
        };
        (admission, existing_host)
    };
    if dismissed {
        super::watchdog::publish_rows(host);
    }
    let quoted = serde_json::to_string(&key).unwrap_or_default();
    let answer = match admission {
        Admission::Start { .. } => return Ok(true),
        Admission::JoinedNote {
            existing_thread_id: Some(existing),
        } => match existing_host {
            Some(machine) => SurfaceResult::ok(serde_json::json!({
                "admission": "JOINED_NOTE",
                "workKey": key,
                "existingThreadId": existing,
                "host": machine,
                "next": format!(
                    "Thread {existing} on {} already runs this work: nothing new started. Send what this request adds to {existing} with thread.send (host {}).",
                    serde_json::to_string(&machine).unwrap_or_default(),
                    serde_json::to_string(&machine).unwrap_or_default()
                ),
            })),
            None => SurfaceResult::ok(serde_json::json!({
                "admission": "JOINED_NOTE",
                "workKey": key,
                "existingThreadId": existing,
                "next": format!(
                    "Thread {existing} already runs this work: nothing new started. Send what this request adds to {existing} with thread.send."
                ),
            })),
        },
        Admission::JoinedNote {
            existing_thread_id: None,
        } => SurfaceResult::ok(serde_json::json!({
            "admission": "JOINED_NOTE",
            "workKey": key,
            "next": "This work is already starting: nothing new started. This request's text was added to it and goes with it when it starts.",
        })),
        Admission::StoppedAgain { until_ms } => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "stopped_again",
            format!(
                "STOPPED_AGAIN: the person stopped the work {quoted} less than a day ago; it stays stopped until {} unless the person resumes it. Nothing started.",
                super::watchdog::clock_text(until_ms)
            ),
            false,
        ),
        Admission::FanoutPaused { until_ms } => SurfaceResult::err(
            ErrorCode::ResourceExhausted,
            "fanout_paused",
            format!(
                "RUNAWAY_FANOUT: this bot started too much work too fast; automatic delegation is paused until {}. Nothing started. Finish or stop running work first, or ask the person.",
                super::watchdog::clock_text(until_ms)
            ),
            true,
        ),
    };
    Err(Box::new(answer))
}

/// The ledger's decision for a local child start (`task.create` / `thread.start`) from a bot's
/// own thread, keyed by the child's title (the key the supervisor tracks its worker under):
/// `Ok(Some(hold))` starts it with a lane held, `Ok(None)` leaves the ledger out (not a bot's
/// thread), `Err(answer)` starts nothing: joined to the same
/// work (JOINED_NOTE), stopped by the person within a day (STOPPED_AGAIN), runaway fan-out
/// paused, or the ledger file could not be written (no decision kept). The request's durable
/// key is its `clientRequestId`, so a retry, also after a restart, gets the same decision.
///
/// With the switch off the bot's lanes and fan-out are not enforced, but its duplicate starts
/// and the person's stops still are ([safety]): the hold it gets holds no lane, only the work's
/// claim until the start settles.
pub fn admit_child_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<crate::api::SurfaceResult>> {
    if !admission_on(host) {
        let Some((bot, request_id)) = bot_caller(host, caller_thread, client_request_id) else {
            return Ok(None);
        };
        let claim = safety::admit(host, &bot, caller_thread, &request_id, title)?;
        return Ok(Some(LaneHold {
            host: host.clone(),
            bot,
            request_id,
            child: None,
            admitted: false,
            sending: false,
            settled: false,
            claim: Some(claim),
        }));
    }
    let Some((bot, request_id)) = ledger_caller(host, caller_thread, client_request_id) else {
        return Ok(None);
    };
    decide(host, &bot, &request_id, title, task, None)?;
    Ok(Some(LaneHold {
        host: host.clone(),
        bot,
        request_id,
        child: None,
        admitted: true,
        sending: false,
        settled: false,
        claim: None,
    }))
}

/// A lane of the bot's ledger held by one `task.create` on another machine
/// ([admit_remote_start]). Its worker never has a card here, so the lane is settled by the call
/// and then by the peer's reports:
/// - dropped or [RemoteLaneHold::failed] before [RemoteLaneHold::sending] (refused, unreachable,
///   cancelled before the launch frame left), or [RemoteLaneHold::failed] after it (the peer
///   refused: nothing started there): the lane is freed at once, unless an earlier frame of the
///   same request may have started the work, or another call of the same request still holds it
///   (calls of one request are counted while under way, [Book::remote_starting], and only the
///   last one frees the lane);
/// - [RemoteLaneHold::started]: the peer runs it; its result report frees the lane
///   ([remote_reported]);
/// - dropped after [RemoteLaneHold::sending] (the reply was lost, the outcome is unknown, as
///   GOAT 1 `ChannelChildWork.ts` markUnknown): the lane stays held; a report naming the frame
///   settles it, and a silence of `remote_silence_ms` frees it ([super::watchdog::scan]).
///
/// A keyed retry of a request whose remote worker is known, or whose result already came here
/// ([WorkLedger::remote_settled]), gets a hold that is not `admitted`: it changes nothing (the
/// peer answers the retry from its own record).
pub struct RemoteLaneHold {
    pub host: Host,
    pub bot: BotId,
    pub request_id: String,
    /// The correlation id of the frame this call sent (None: none left yet).
    pub sent: Option<String>,
    /// Holds (and counts in [Book::remote_starting]) a lane of the ledger.
    pub admitted: bool,
    pub settled: bool,
    /// The switch-off safety gate's claim on the work's key ([safety]), released when the call
    /// settles.
    claim: Option<SafetyClaim>,
}

impl Book {
    fn mark_remote(&mut self, request_id: &str) {
        *self
            .remote_starting
            .entry(request_id.to_owned())
            .or_default() += 1;
    }

    /// Unmark one call of the request; returns whether it was the only one under way.
    fn unmark_remote(&mut self, request_id: &str) -> bool {
        let Some(n) = self.remote_starting.get_mut(request_id) else {
            return true;
        };
        let alone = *n <= 1;
        *n = n.saturating_sub(1);
        if *n == 0 {
            self.remote_starting.remove(request_id);
        }
        alone
    }

    /// A call of remote request `request_id` ends without using its lane (refused, no frame
    /// sent): its count goes, and when it was the last call under way a lane its request holds
    /// with nothing sent is freed ([WorkLedger::abandon_remote]).
    fn give_up_remote(&mut self, host: &Host, bot: &BotId, request_id: &str) {
        let alone = self.unmark_remote(request_id);
        let before = self.ledger.entries.len();
        self.ledger.abandon_remote(bot, request_id, None, alone);
        if self.ledger.entries.len() != before {
            self.write(host);
        }
    }
}

impl RemoteLaneHold {
    /// The launch frame `correlation_id` is about to leave. It is written first, so a
    /// report that arrives before the reply, or after a restart, finds its work. When it cannot
    /// be written the frame must not leave (Err): nothing could settle what it starts.
    pub fn sending(&mut self, correlation_id: &str) -> Result<(), String> {
        if self.admitted {
            let (bot, request_id) = (&self.bot, self.request_id.as_str());
            change(&self.host, |l| {
                l.remote_sending(bot, request_id, correlation_id)
            })
            .map_err(|err| err.to_string())??;
        }
        self.sent = Some(correlation_id.to_owned());
        Ok(())
    }

    /// The peer started the work: worker `thread`, reports under `correlation_id` (on a replay
    /// of the request, the first frame's). The lane stays held until a report of it settles it
    /// or the silence bound frees it: an answer alone never proves the work ended.
    pub fn started(mut self, correlation_id: &str, thread: Option<&ThreadId>) {
        self.settled = true;
        safety::release(&self.host, self.claim.take());
        if !self.admitted {
            return;
        }
        let now = super::watchdog::now_ms();
        let mut book = book(&self.host);
        book.unmark_remote(&self.request_id);
        let (bot, request_id) = (&self.bot, self.request_id.as_str());
        book.ledger
            .remote_started(bot, request_id, correlation_id, thread, now);
        book.write(&self.host);
    }

    /// Nothing started on the peer for this call (it refused the frame, or none left).
    pub fn failed(mut self) {
        self.settled = true;
        safety::release(&self.host, self.claim.take());
        self.release();
    }

    fn release(&self) {
        if !self.admitted {
            return;
        }
        let mut book = book(&self.host);
        let alone = book.unmark_remote(&self.request_id);
        let (bot, request_id) = (&self.bot, self.request_id.as_str());
        book.ledger
            .abandon_remote(bot, request_id, self.sent.as_deref(), alone);
        book.write(&self.host);
    }
}

impl Drop for RemoteLaneHold {
    fn drop(&mut self) {
        safety::release(&self.host, self.claim.take());
        if self.settled {
            return;
        }
        if self.sent.is_some() {
            if self.admitted {
                book(&self.host).unmark_remote(&self.request_id);
                tracing::debug!(target: "goat2_host_core::bot::work_ledger", bot = %self.bot, "remote bot work launched with no answer; its lane waits for the peer's report or the silence bound");
            }
            return;
        }
        self.release();
    }
}

/// The ledger's decision for a bot's `task.create` on another machine (`remote_host`), with
/// the answers of [admit_child_start]: `Ok(Some(hold))` sends it with a lane held
/// ([RemoteLaneHold]), `Ok(None)` leaves the ledger out, `Err(answer)` sends nothing.
/// With the switch off the hold holds no lane, only the work's claim while the call is under
/// way ([safety]): the worker has no card here, so the claim is all this host sees of it.
pub fn admit_remote_start(
    host: &Host,
    caller_thread: &ThreadId,
    title: &str,
    task: &str,
    client_request_id: Option<&str>,
    remote_host: &str,
) -> Result<Option<RemoteLaneHold>, Box<crate::api::SurfaceResult>> {
    if !admission_on(host) {
        let Some((bot, request_id)) = bot_caller(host, caller_thread, client_request_id) else {
            return Ok(None);
        };
        let claim = safety::admit(host, &bot, caller_thread, &request_id, title)?;
        return Ok(Some(RemoteLaneHold {
            host: host.clone(),
            bot,
            request_id,
            sent: None,
            admitted: false,
            settled: false,
            claim: Some(claim),
        }));
    }
    let Some((bot, request_id)) = ledger_caller(host, caller_thread, client_request_id) else {
        return Ok(None);
    };
    // Counted as under way and decided under one lock of the ledger ([decide]).
    let admitted = decide(host, &bot, &request_id, title, task, Some(remote_host))?;
    Ok(Some(RemoteLaneHold {
        host: host.clone(),
        bot,
        request_id,
        sent: None,
        admitted,
        settled: false,
        claim: None,
    }))
}

/// Hook (a peer's report reached this host, its correlation and peer checked,
/// [goat2_host_core::mcp::remote_dispatch]): settle the bot's remote work it names. A result
/// (`completed` / `failed`, the worker's own `origin.report` or the run-end report the peer
/// sends for it) frees the work's lane; progress and questions restart its silence clock.
pub fn remote_reported(
    host: &Host,
    correlation_id: &str,
    remote_thread: &ThreadId,
    status: crate::api::OriginReportStatus,
) {
    use crate::api::OriginReportStatus;
    let kind = match status {
        OriginReportStatus::Completed | OriginReportStatus::Failed => RemoteReport::Result,
        OriginReportStatus::NeedsInput => RemoteReport::NeedsInput,
        OriginReportStatus::Progress => RemoteReport::Progress,
    };
    let now = super::watchdog::now_ms();
    let mut book = book(host);
    match book
        .ledger
        .remote_report_as(correlation_id, remote_thread, kind, now)
    {
        None => {}
        // A sign of life: written with the next tick, as a card's progress is.
        Some(RemoteSettled::Alive) => book.dirty = true,
        Some(RemoteSettled::Done) => book.write(host),
    }
}

/// A keyed retry that finds its child made but never sent its task (a crash or a cancelled call
/// between the steps, or a lane the supervisor released since): the child takes a lane before
/// its task goes. Same answers as [admit_child_start], keyed by the child's title. A child that
/// holds its lane already gets a hold that only marks its start ([starting]), so the
/// supervisor does not release that lane while the task is under way.
pub fn admit_replayed_child(
    host: &Host,
    caller_thread: &ThreadId,
    child: &goat2_contracts::ThreadCard,
    task: &str,
    client_request_id: Option<&str>,
) -> Result<Option<LaneHold>, Box<crate::api::SurfaceResult>> {
    if !admission_on(host) {
        return Ok(None);
    }
    let Some(bot) =
        super::registry::bot_of_thread(host, caller_thread).filter(|b| b.archived_at.is_none())
    else {
        return Ok(None);
    };
    // Checked and marked under one lock: the supervisor's release ([super::watchdog]) checks
    // the mark under the same lock, so it cannot free the lane in between.
    let held = {
        let mut book = book(host);
        let live = book.ledger.has_live(&child.id);
        if live {
            book.mark(&child.id);
        }
        live
    };
    if held {
        return Ok(Some(LaneHold {
            host: host.clone(),
            bot: bot.bot_id,
            request_id: String::new(),
            child: Some(child.id.clone()),
            admitted: false,
            sending: false,
            settled: false,
            claim: None,
        }));
    }
    let hold = admit_child_start(host, caller_thread, &child.title, task, client_request_id)?;
    Ok(hold.map(|mut hold| {
        hold.bind(&child.id);
        hold
    }))
}

/// Work on this machine that never got a worker leaves the ledger
/// ([super::watchdog::expire_unstarted]). Kept: a start whose call still runs here, and released
/// work while its bot is in a run or has messages it has not read, which may ask for the start.
pub(super) fn expire_unstarted(host: &Host, now_ms: i64) -> Vec<super::watchdog::WatchdogAlert> {
    let unclaimed: std::collections::BTreeSet<BotId> = with(host, |l| {
        l.entries
            .iter()
            .filter(|e| {
                e.state == WorkState::Running && e.thread_id.is_none() && e.request_id.is_none()
            })
            .map(|e| e.bot_id.clone())
            .collect()
    });
    // Read before the ledger's lock: the bots and their threads have locks of their own.
    let busy: std::collections::BTreeSet<BotId> = unclaimed
        .into_iter()
        .filter(|id| {
            host.bot(id)
                .filter(|b| b.archived_at.is_none())
                .and_then(|b| host.store().fold(&b.session_thread_id))
                .is_some_and(|f| f.active_run_id.is_some() || !f.queued_inputs.is_empty())
        })
        .collect();
    let mut book = book(host);
    let Book {
        ledger,
        local_starting,
        ..
    } = &mut *book;
    super::watchdog::expire_unstarted(ledger, now_ms, |e| match &e.request_id {
        Some(id) => local_starting.contains_key(id),
        None => busy.contains(&e.bot_id),
    })
}

/// The supervisor's release of an admitted worker that never got its task: under one lock, the
/// worker must not be starting ([starting]), its entry must still be live with no run seen, and
/// `never_ran` (read from the store now, inside the lock) must hold. A start marks the worker
/// under the same lock before its task can go, so it cannot slip in between. Returns whether the
/// lane was freed.
pub(crate) fn release_if_never_started(
    host: &Host,
    thread: &ThreadId,
    now_ms: i64,
    never_ran: impl FnOnce() -> bool,
) -> bool {
    let mut book = book(host);
    let unstarted = book
        .ledger
        .entry_for_thread(thread)
        .is_some_and(|e| e.state == WorkState::Running && e.run.is_none());
    if book.starting.contains_key(thread) || !unstarted || !never_ran() {
        return false;
    }
    book.ledger.ended(thread, true, now_ms);
    book.write(host);
    true
}
