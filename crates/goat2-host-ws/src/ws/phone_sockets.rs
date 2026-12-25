//! The open `/ws` sockets of each phone, and what a newer one does to the older ones.
//!
//! A phone that leaves a network does not close its socket. The host hears nothing and keeps the connection, with its
//! subscriptions, its presence and its Pen session, until three heartbeats went unanswered. When the same phone opens
//! another socket the host has a reason to ask sooner: every older one is challenged, its connection sends a `ping` at
//! once, and one that hears nothing from the phone in time is dropped.
//!
//! It is only a question. A phone may hold two sockets for a while (it races two routes), and two sockets that ended
//! each other would reconnect forever, so a socket that answers stays. The newer socket waits for none of this.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::Message;
use futures_util::SinkExt as _;
use goat2_contracts::HostFrame;
use tokio::sync::watch;
use tokio::time::Instant;

/// How long the host waits for a challenged phone.
#[derive(Debug, Clone, Copy)]
struct Waits {
    /// For the connection to end the write it is in, so that it can send the ping. It hears nothing during that time,
    /// and a slow phone reads a large page for a while.
    write: Duration,
    /// For an answer to the ping: with the default options the phone's own pong timeout, 10 s
    /// (`KEEPALIVE_PONG_TIMEOUT_MS` in goat2-client-core).
    answer: Duration,
}

/// A phone as its Pen session proved it: its id and Noise key.
type Key = (String, String);

/// What a connection and its watch share.
#[derive(Debug, Default)]
struct Line {
    /// Challenges so far.
    asked: watch::Sender<u64>,
    /// The challenge the last ping answered to, once it was written.
    pinged: watch::Sender<u64>,
    /// Messages received from the phone.
    heard: AtomicU64,
}

#[derive(Debug)]
pub(super) struct PhoneSockets {
    waits: Waits,
    open: Mutex<HashMap<Key, Vec<Arc<Line>>>>,
}

impl PhoneSockets {
    /// `silence` is how long a phone may stay silent while the host waits for it (`WsOptions::phone_answer_wait`).
    pub(super) fn new(silence: Duration) -> Arc<Self> {
        Arc::new(Self {
            waits: Waits {
                write: silence,
                answer: silence / 3,
            },
            open: Mutex::default(),
        })
    }

    /// Lists a phone's new socket and challenges its older ones.
    pub(super) fn opened(self: &Arc<Self>, id: &str, noise_pub: &str) -> PhoneSocket {
        let key = (id.to_owned(), noise_pub.to_owned());
        let line = Arc::new(Line::default());
        let mut open = self.open.lock().unwrap_or_else(|p| p.into_inner());
        let lines = open.entry(key.clone()).or_default();
        for older in lines.iter() {
            older.asked.send_modify(|n| *n += 1);
        }
        lines.push(line.clone());
        drop(open);
        PhoneSocket {
            sockets: self.clone(),
            key,
            line,
        }
    }
}

/// One listed socket. Dropping it takes it off the list.
#[derive(Debug)]
pub(super) struct PhoneSocket {
    sockets: Arc<PhoneSockets>,
    key: Key,
    line: Arc<Line>,
}

impl Drop for PhoneSocket {
    fn drop(&mut self) {
        let mut open = self.sockets.open.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(lines) = open.get_mut(&self.key) {
            lines.retain(|line| !Arc::ptr_eq(line, &self.line));
            if lines.is_empty() {
                open.remove(&self.key);
            }
        }
    }
}

impl PhoneSocket {
    /// The connection's side.
    pub(super) fn challenge(&self) -> Challenge {
        Challenge {
            asked: self.line.asked.subscribe(),
            line: self.line.clone(),
        }
    }

    /// Resolves once a newer socket of the phone asked and this one heard nothing in time. It runs beside the
    /// connection, whose task cannot look at a clock while a write waits.
    pub(super) async fn abandoned(&self) {
        let mut asked = self.line.asked.subscribe();
        loop {
            let Ok(challenge) = asked.wait_for(|n| *n > 0).await.map(|n| *n) else {
                return std::future::pending().await;
            };
            let heard = self.line.heard.load(Ordering::SeqCst);
            let mut pinged = self.line.pinged.subscribe();
            let written = pinged.wait_for(|n| *n >= challenge);
            let until = match tokio::time::timeout(self.sockets.waits.write, written).await {
                Ok(_) => Instant::now() + self.sockets.waits.answer,
                Err(_) => Instant::now(),
            };
            tokio::time::sleep_until(until).await;
            if self.line.heard.load(Ordering::SeqCst) == heard {
                return;
            }
            // Heard: the next question is a later socket's.
            if asked.wait_for(|n| *n > challenge).await.is_err() {
                return std::future::pending().await;
            }
        }
    }
}

/// How a connection takes part: it reports what it hears and sends the ping it is asked for.
#[derive(Debug)]
pub(in crate::ws) struct Challenge {
    asked: watch::Receiver<u64>,
    line: Arc<Line>,
}

impl Challenge {
    /// A message arrived from the phone.
    pub(in crate::ws) fn heard(&self) {
        self.line.heard.fetch_add(1, Ordering::SeqCst);
    }

    /// Resolves when a ping is due.
    async fn due(&mut self) {
        let answered = *self.line.pinged.borrow();
        if self.asked.wait_for(|n| *n > answered).await.is_err() {
            std::future::pending().await
        }
    }

    /// The ping was written.
    fn pinged(&self) {
        self.line.pinged.send_replace(*self.asked.borrow());
    }
}

/// Resolves when a newer socket of the phone asked this connection for a ping; never without a [Challenge].
pub(in crate::ws) async fn challenged(challenge: &mut Option<Challenge>) {
    match challenge {
        Some(challenge) => challenge.due().await,
        None => std::future::pending().await,
    }
}

/// Writes the ping now, whatever is queued or unconfirmed. False: the socket is gone.
pub(in crate::ws) async fn send_ping<S>(sink: &mut S, challenge: &Option<Challenge>) -> bool
where
    S: futures_util::Sink<Message> + Unpin,
{
    let ping = HostFrame::Ping {
        at: crate::util::now_rfc3339(),
    };
    let Ok(ping) = serde_json::to_string(&ping) else {
        return false;
    };
    let sent = sink.send(Message::Text(ping.into())).await.is_ok();
    if let Some(challenge) = challenge {
        challenge.pinged();
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: (&str, &str) = ("phone-a", "key-a");

    const WRITE_WAIT: Duration = Duration::from_secs(30);
    const ANSWER_WAIT: Duration = Duration::from_secs(10);

    fn sockets() -> Arc<PhoneSockets> {
        PhoneSockets::new(WRITE_WAIT)
    }

    /// How long until the socket is given up, within an hour of the paused clock.
    async fn given_up_after(socket: &PhoneSocket) -> Option<Duration> {
        let start = Instant::now();
        tokio::time::timeout(Duration::from_secs(3600), socket.abandoned())
            .await
            .ok()
            .map(|()| start.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn an_older_socket_that_hears_nothing_after_its_ping_is_given_up() {
        let sockets = sockets();
        let older = sockets.opened(PHONE.0, PHONE.1);
        let mut line = older.challenge();
        let newer = sockets.opened(PHONE.0, PHONE.1);
        line.due().await;
        line.pinged();
        assert_eq!(given_up_after(&older).await, Some(ANSWER_WAIT));
        assert_eq!(
            given_up_after(&newer).await,
            None,
            "nobody asked the newest"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn an_older_socket_that_answers_stays_and_is_asked_again_by_the_next() {
        let sockets = sockets();
        let older = Arc::new(sockets.opened(PHONE.0, PHONE.1));
        let mut line = older.challenge();
        let watch = tokio::spawn({
            let older = older.clone();
            async move { older.abandoned().await }
        });
        let _second = sockets.opened(PHONE.0, PHONE.1);
        line.due().await;
        line.pinged();
        tokio::time::sleep(Duration::from_secs(1)).await;
        line.heard();
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert!(!watch.is_finished(), "it answered");
        let _third = sockets.opened(PHONE.0, PHONE.1);
        line.due().await;
        line.pinged();
        tokio::time::sleep(ANSWER_WAIT + Duration::from_secs(1)).await;
        assert!(watch.is_finished(), "silent the second time");
    }

    #[tokio::test(start_paused = true)]
    async fn a_socket_that_cannot_write_its_ping_gets_longer() {
        let sockets = sockets();
        let older = sockets.opened(PHONE.0, PHONE.1);
        let _newer = sockets.opened(PHONE.0, PHONE.1);
        assert_eq!(given_up_after(&older).await, Some(WRITE_WAIT));
    }

    #[tokio::test(start_paused = true)]
    async fn only_older_sockets_of_the_same_phone_and_key_are_asked() {
        let sockets = sockets();
        let other_phone = sockets.opened("phone-b", "key-b");
        let other_key = sockets.opened(PHONE.0, "key-c");
        let closed = sockets.opened(PHONE.0, PHONE.1);
        drop(closed);
        let _newer = sockets.opened(PHONE.0, PHONE.1);
        assert_eq!(given_up_after(&other_phone).await, None);
        assert_eq!(given_up_after(&other_key).await, None);
        assert_eq!(sockets.open.lock().unwrap().len(), 3);
        drop((other_phone, other_key, _newer));
        assert!(sockets.open.lock().unwrap().is_empty(), "no phone is kept");
    }
}
