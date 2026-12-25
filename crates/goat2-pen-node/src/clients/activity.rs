//! Whether the phone of a client session is still there (contract "Phone slots").
//!
//! A phone that lost its network closes nothing: its sessions stay open until their path gives up, 90 s on a relay.
//! These are the node's own signs that nobody is there.
//!
//! Owner: lane P2-H (phones and browsers). Ports `pen/internal/daemon/activity.go`.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use goat2_pen_proto::wire::close_code;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::sync::Notify;

use super::live::ClientLive;

/// How long a session may bring no record before it counts as silent (`phoneSilentAfter`). The host pings a phone's
/// socket every 30 s, and the phone answers.
pub const PHONE_SILENT_AFTER: Duration = Duration::from_secs(45);
/// Replaces it once the program closed its side, or while the node could not read on from the program for that long (it
/// is sending, or the phone's window is full): a phone that is there returns credit (`phoneStuckAfter`).
pub const PHONE_STUCK_AFTER: Duration = Duration::from_secs(10);
/// How long a session outlives its program without a record (`phoneGoneAfter`).
pub const PHONE_GONE_AFTER: Duration = Duration::from_secs(30);

/// The monotonic clock of phones' silence.
pub type PhoneClock = Arc<dyn Fn() -> Instant + Send + Sync>;

struct State {
    heard: Instant,
    /// Since when the node has not been reading from the program (None while it reads).
    away: Option<Instant>,
    /// When the program closed its side.
    closed: Option<Instant>,
}

/// What a client session's two sides did last (`clientActivity`). Its lock is a leaf.
pub struct ClientActivity {
    now: PhoneClock,
    st: Mutex<State>,
    ended: Notify,
}

impl std::fmt::Debug for ClientActivity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientActivity")
            .field("silence", &self.silence())
            .finish_non_exhaustive()
    }
}

impl ClientActivity {
    pub fn new(now: PhoneClock) -> Self {
        let at = now();
        ClientActivity {
            now,
            st: Mutex::new(State {
                heard: at,
                away: Some(at),
                closed: None,
            }),
            ended: Notify::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Notes a record of any type from the phone.
    pub fn record(&self) {
        let now = (self.now)();
        self.lock().heard = now;
    }

    /// How long the phone has been silent, and whether that is long enough to give its session up for a newer one.
    pub fn silence(&self) -> (Duration, bool) {
        let now = (self.now)();
        let st = self.lock();
        let quiet = now.saturating_duration_since(st.heard);
        let stuck = st.closed.is_some()
            || st
                .away
                .is_some_and(|a| now.saturating_duration_since(a) >= PHONE_STUCK_AFTER);
        (
            quiet,
            quiet >= PHONE_SILENT_AFTER || stuck && quiet >= PHONE_STUCK_AFTER,
        )
    }

    /// How long until a session whose program closed is given up: [`PHONE_GONE_AFTER`] from the later of that close and
    /// the last record, so an answer that took minutes still reaches the phone. None while the program is open.
    fn gone_in(&self) -> Option<Duration> {
        let now = (self.now)();
        let st = self.lock();
        let from = st.closed?.max(st.heard);
        Some((from + PHONE_GONE_AFTER).saturating_duration_since(now))
    }

    fn reading(&self) {
        self.lock().away = None;
    }

    fn read(&self, end: bool) {
        let now = (self.now)();
        let mut st = self.lock();
        st.away = Some(now);
        if end && st.closed.is_none() {
            st.closed = Some(now);
            drop(st);
            self.ended.notify_one();
        }
    }
}

/// The program's side of a client session, watched (`programReader`).
pub(super) struct ProgramReader<R> {
    pub inner: R,
    pub live: Arc<ClientLive>,
}

impl<R: AsyncRead + Unpin> AsyncRead for ProgramReader<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        self.live.activity.reading();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(r) = &r {
            self.live
                .activity
                .read(r.is_err() || buf.filled().len() == before);
        }
        r
    }
}

/// `watchGonePhone`: closes the session 4408 once its program closed and the phone stayed silent, so its slot returns
/// (waking at least once a second, so a test clock is seen promptly).
pub(super) async fn watch_gone_phone(live: Arc<ClientLive>) {
    tokio::select! {
        () = live.session.cut().cut_done() => return,
        () = live.activity.ended.notified() => {}
    }
    while let Some(left) = live.activity.gone_in() {
        if left.is_zero() {
            live.close(close_code::TIMEOUT);
            return;
        }
        tokio::select! {
            () = live.session.cut().cut_done() => return,
            () = tokio::time::sleep(left.min(Duration::from_secs(1))) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `activity_test.go`: only a session that cannot go on is silent after 10 s, any other after 45 s, and any record
    /// starts the time again.
    #[test]
    fn when_a_session_counts_as_silent() {
        let at = Arc::new(Mutex::new(Instant::now()));
        let clock: PhoneClock = {
            let at = Arc::clone(&at);
            Arc::new(move || *at.lock().unwrap())
        };
        let pass = |d: Duration| *at.lock().unwrap() += d;
        let new = || ClientActivity::new(Arc::clone(&clock));
        let (reading, stuck, closed) = (new(), new(), new());
        reading.reading();
        closed.read(true);
        assert_eq!(reading.gone_in(), None);
        assert_eq!(closed.gone_in(), Some(PHONE_GONE_AFTER));
        let ms = Duration::from_millis(1);
        pass(PHONE_STUCK_AFTER - ms);
        assert!(!reading.silence().1 && !stuck.silence().1 && !closed.silence().1);
        pass(ms);
        assert!(!reading.silence().1 && stuck.silence().1 && closed.silence().1);
        stuck.record();
        assert!(!stuck.silence().1, "a phone that returns credit is there");
        pass(PHONE_SILENT_AFTER - PHONE_STUCK_AFTER);
        assert!(reading.silence().1);
    }
}
