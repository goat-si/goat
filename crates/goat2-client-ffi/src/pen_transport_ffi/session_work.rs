//! What runs on the host socket of a machine, for its direct link: requests without an answer and the turn on the screen.
//! While there is any, the host pings the phone every second instead of every 15 s.

use std::borrow::Cow;
use std::time::Duration;

use serde::Deserialize;

use super::manager::guard_ffi;
use super::progress::InboundProgress;
use super::{PenTransportError, PenTransportManager};

/// The socket that carries the requests and thread streams. Speech, device and pairing sockets live for one task.
const HOST_WS_PATH: &str = "/ws";

#[derive(Deserialize)]
struct Envelope<'a> {
    #[serde(rename = "type", borrow, default)]
    kind: Cow<'a, str>,
    #[serde(rename = "reqId", borrow, default)]
    req_id: Option<Cow<'a, str>>,
}

/// The id a request and its answer share. A keepalive is no work.
fn request_id(text: &str) -> Option<String> {
    if !text.contains("\"reqId\"") {
        return None;
    }
    let envelope: Envelope<'_> = serde_json::from_str(text).ok()?;
    if matches!(&*envelope.kind, "ping" | "pong") {
        return None;
    }
    envelope.req_id.map(Cow::into_owned)
}

impl InboundProgress {
    /// The dial of `ws_path` is over. Only the host socket reports: any other one counts as working while it is open.
    pub(super) fn follow_work(&self, ws_path: &str) {
        if ws_path.split('?').next() == Some(HOST_WS_PATH)
            && let Some(work) = self.work()
        {
            work.follow();
        }
    }

    /// Call it before `text` goes to the socket: its answer may be here at once.
    pub(super) fn observe_request(&self, text: &str) {
        if let Some(work) = self.work()
            && let Some(id) = request_id(text)
        {
            work.request_sent(&id);
        }
    }

    pub(super) fn observe_answer(&self, text: &str) {
        if let Some(work) = self.work()
            && work.waits_for_answers()
            && let Some(id) = request_id(text)
        {
            work.request_answered(&id);
        }
    }
}

impl PenTransportManager {
    /// The request counts as work for as long as its caller waits, unless its answer is already here.
    pub(crate) fn set_request_timeout(&self, socket_id: &str, id: &str, timeout: Duration) {
        if let Ok(slot) = self.lookup_active_slot(socket_id)
            && let Some(work) = slot.inbound.work()
        {
            work.request_waits(id, timeout);
        }
    }

    /// Whether a turn runs in the thread on the screen, which is on the machine of this socket.
    pub(crate) fn set_socket_turn(
        &self,
        socket_id: &str,
        runs: bool,
    ) -> Result<(), PenTransportError> {
        guard_ffi(Some(&self.inner.panics_caught), || {
            if let Some(work) = self.lookup_active_slot(socket_id)?.inbound.work() {
                work.set_turn(runs);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
impl PenTransportManager {
    /// A host socket at rest on a direct link.
    pub(crate) fn insert_test_direct_socket(&self, socket_id: &str) {
        self.insert_test_active_slot(socket_id, false);
        let slot = self.lookup_active_slot(socket_id).expect("slot");
        slot.inbound
            .opened(Some(goat2_mobile_transport::liveness::LinkStats::new()));
        slot.inbound.follow_work(HOST_WS_PATH);
    }

    pub(crate) fn test_socket_works(&self, socket_id: &str) -> bool {
        let slot = self.lookup_active_slot(socket_id).expect("slot");
        slot.inbound.work().expect("link").is_working()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_mobile_transport::liveness::{LinkStats, WORK_HOLD};

    async fn rested(ws_path: &str) -> InboundProgress {
        let progress = InboundProgress::default();
        progress.opened(Some(LinkStats::new()));
        progress.follow_work(ws_path);
        tokio::time::advance(WORK_HOLD).await;
        progress
    }

    fn works(progress: &InboundProgress) -> bool {
        progress.work().expect("link").is_working()
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_is_work_until_its_own_answer() {
        let p = rested("/ws").await;
        assert!(!works(&p));
        p.observe_request(r#"{"type":"send_input","reqId":"a","text":"hi \"reqId\" \u00e9"}"#);
        tokio::time::advance(Duration::from_secs(20)).await;
        p.observe_answer(r#"{"type":"thread_event","threadId":"t"}"#);
        p.observe_answer(r#"{"type":"ok","reqId":"b"}"#);
        assert!(works(&p));
        p.observe_answer(r#"{"type":"ok","reqId":"a","result":{"reqId":"x"}}"#);
        tokio::time::advance(WORK_HOLD).await;
        assert!(!works(&p));
    }

    #[tokio::test(start_paused = true)]
    async fn a_keepalive_is_no_work() {
        let p = rested("/ws").await;
        p.observe_request(r#"{"type":"ping","reqId":"k"}"#);
        p.observe_request(r#"{"type":"client_ping","id":3}"#);
        p.observe_request("not json \"reqId\"");
        assert!(!works(&p));
    }

    #[tokio::test(start_paused = true)]
    async fn a_socket_for_one_task_works_while_it_is_open() {
        for path in ["/ws/speech/live", "/ws/device-stream?device=a", "/wsx"] {
            assert!(works(&rested(path).await), "{path}");
        }
    }
}
