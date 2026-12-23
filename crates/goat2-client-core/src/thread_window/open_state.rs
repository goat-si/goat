//! Why messages did not arrive, and what a thread screen says about its connection.

/// How a request for messages ended without them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenError<'a> {
    /// The host or the hub in front of it answered with an error frame.
    Refused { code: &'a str, message: &'a str },
    /// The connection stood and no answer came in time.
    TimedOut,
    /// There was no connection, or it ended before the answer.
    ConnectionLost,
    /// The computer ended this phone's session.
    SessionEnded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFailure {
    Slow,
    Offline,
    /// The hub answered that the thread's own computer is not reachable. Shown as offline, but the socket is fine.
    Unreachable,
    SignInRequired,
    /// The computer confirmed that the thread is gone. The only failure that may take messages off the screen.
    Deleted,
    HostError,
}

/// `thread_id` is the id the request carried on the wire.
pub fn classify_open_failure(error: &OpenError<'_>, thread_id: &str) -> OpenFailure {
    match error {
        OpenError::TimedOut => OpenFailure::Slow,
        OpenError::ConnectionLost => OpenFailure::Offline,
        OpenError::SessionEnded => OpenFailure::SignInRequired,
        OpenError::Refused { code, message } => match *code {
            "revoked" | "unauthorized" | "unauthenticated" | "not_admitted" => {
                OpenFailure::SignInRequired
            }
            "thread_missing" | "thread_not_found" | "thread_deleted" | "not_found" => {
                OpenFailure::Deleted
            }
            "store_error" if missing_thread(message) == Some(thread_id) => OpenFailure::Deleted,
            "remote_unreachable" => OpenFailure::Unreachable,
            "timeout" | "pending_limit_exceeded" => OpenFailure::Slow,
            _ if message.to_ascii_lowercase().contains("timed out") => OpenFailure::Slow,
            _ => OpenFailure::HostError,
        },
    }
}

/// The thread a `store_error` calls missing. `StoreError::ThreadMissing` (goat2-thread-store) has no code of its own on the
/// wire, only the text `thread <id> does not exist`. The id matters: a fork can fail because of a thread it came from.
fn missing_thread(message: &str) -> Option<&str> {
    let (before, _) = message.split_once(" does not exist")?;
    let (lead, id) = before.rsplit_once(' ')?;
    lead.ends_with("thread").then_some(id)
}

/// What the screen says about the connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkState {
    /// Nothing, which is what a healthy thread shows.
    #[default]
    Quiet,
    Syncing,
    Slow,
    /// The last refresh failed, and what shows was saved earlier.
    Stale,
    Offline,
    /// The person asked to connect again.
    Reconnecting,
    SignInRequired,
}

pub const SYNCING_DELAY_MS: u64 = 800;
pub const SLOW_DELAY_MS: u64 = 4_000;
pub const OFFLINE_DELAY_MS: u64 = 5_000;
pub const MIN_LABEL_MS: u64 = 600;

/// What is known about the connection now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkFacts {
    /// When the oldest request that is still open started.
    pub waiting_since_ms: Option<u64>,
    /// The same for requests the person waits for. A refresh that follows a live event names itself only when it is slow.
    pub syncing_since_ms: Option<u64>,
    pub socket_down_since_ms: Option<u64>,
    pub is_reconnecting: bool,
    /// How the last load failed, until one succeeds.
    pub failure: Option<OpenFailure>,
}

/// The label on screen and since when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShownLink {
    pub state: LinkState,
    pub since_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinkStep {
    pub shown: ShownLink,
    /// When to look again. `None` when only a new fact can change the label.
    pub next_check_ms: Option<u64>,
}

/// Moves the label on screen to `now_ms`. Each label waits before it shows and then stays a moment, so a healthy connection
/// shows nothing and one that comes and goes does not flash.
pub fn advance_link(shown: ShownLink, facts: &LinkFacts, now_ms: u64) -> LinkStep {
    let target = link_target(facts, now_ms);
    let mut shown = shown;
    if target != shown.state {
        let may_leave_at = shown.since_ms.saturating_add(MIN_LABEL_MS);
        if shown.state != LinkState::Quiet && now_ms < may_leave_at {
            return LinkStep {
                shown,
                next_check_ms: Some(may_leave_at),
            };
        }
        shown = ShownLink {
            state: target,
            since_ms: now_ms,
        };
    }
    let next_check_ms = [
        (facts.waiting_since_ms, SLOW_DELAY_MS),
        (facts.syncing_since_ms, SYNCING_DELAY_MS),
        (facts.socket_down_since_ms, OFFLINE_DELAY_MS),
    ]
    .into_iter()
    .filter_map(|(since, delay)| Some(since?.saturating_add(delay)))
    .filter(|at| *at > now_ms)
    .min();
    LinkStep {
        shown,
        next_check_ms,
    }
}

fn link_target(facts: &LinkFacts, now_ms: u64) -> LinkState {
    let passed = |since: Option<u64>, delay| {
        since.is_some_and(|since| now_ms.saturating_sub(since) >= delay)
    };
    if facts.failure == Some(OpenFailure::SignInRequired) {
        LinkState::SignInRequired
    } else if facts.is_reconnecting {
        LinkState::Reconnecting
    } else if facts.failure == Some(OpenFailure::Unreachable)
        || passed(facts.socket_down_since_ms, OFFLINE_DELAY_MS)
    {
        LinkState::Offline
    } else if passed(facts.waiting_since_ms, SLOW_DELAY_MS) {
        LinkState::Slow
    } else if passed(facts.syncing_since_ms, SYNCING_DELAY_MS) {
        LinkState::Syncing
    } else {
        match facts.failure {
            None => LinkState::Quiet,
            // A socket that just dropped shows nothing yet, nor does the refresh it took along.
            Some(OpenFailure::Offline) if facts.socket_down_since_ms.is_some() => LinkState::Quiet,
            Some(_) => LinkState::Stale,
        }
    }
}
