//! The event socket of one Live v2 call: a writer that never blocks the recorder, and a reader that
//! says how a socket ended, because only an intended close ends a call that can be picked up again.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    LIVE_V2_SERVER_MAX_BYTES, LiveV2Id as Id, LiveV2Payload, LiveV2ServerFrame as Frame,
};
use tokio::sync::{broadcast, mpsc};
use tokio::time::{Instant, timeout};

use super::{MEDIA_QUEUE, Timeline, lock};

const SEND_TIMEOUT: Duration = Duration::from_secs(10);
/// A page that is navigated away from closes with 1001, and a plain close carries 1000 or no code.
const INTENDED_CLOSE_CODES: [u16; 3] = [1000, 1001, 1005];

/// What a page understands beyond the first version of the wire. It asks in the socket's query, which
/// older hosts ignore. Older pages do not ask, and get exactly the frames they always got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SocketCaps {
    /// Reads the approval payload of a job. Older decoders refuse a frame with an unknown field.
    pub approval: bool,
    /// Opens a new socket for the same call after a loss.
    pub reattach: bool,
}
impl SocketCaps {
    pub(in super::super) fn parse(raw: Option<&str>) -> Self {
        let has = |name: &str| {
            raw.unwrap_or_default()
                .split(',')
                .any(|cap| cap.trim() == name)
        };
        Self {
            approval: has("approval"),
            reattach: has("reattach"),
        }
    }
}

/// How long a call outlives its socket, and how soon a silent socket counts as lost.
#[derive(Clone, Copy, Debug)]
pub struct DetachPolicy {
    pub hold: Duration,
    pub ping: Duration,
    pub silence: Duration,
}
impl Default for DetachPolicy {
    fn default() -> Self {
        Self {
            hold: Duration::from_secs(120),
            ping: Duration::from_secs(20),
            silence: Duration::from_secs(50),
        }
    }
}

type Audio = (Id, Vec<u8>);

pub(super) enum Input {
    Message(Message),
    /// The page closed the socket on purpose.
    Closed,
    /// The socket broke, went silent or was closed for a transport reason.
    Lost,
    /// A frame could not be sent at any size: another socket would fail the same way.
    Broken,
}

pub(super) struct Wire {
    input: SplitStream<WebSocket>,
    pub(super) audio: mpsc::Sender<Audio>,
    pub(super) resync: mpsc::Sender<()>,
    writer: tokio::task::JoinHandle<()>,
    broken: Arc<AtomicBool>,
    heard: Instant,
    /// Only a page that can come back is held to the heartbeat.
    silence: Option<Duration>,
}

impl Wire {
    pub(super) fn attach(
        socket: WebSocket,
        rec: Timeline,
        caps: SocketCaps,
        policy: DetachPolicy,
    ) -> Self {
        let (sink, input) = socket.split();
        let (audio, pcm) = mpsc::channel(MEDIA_QUEUE);
        let (resync, requests) = mpsc::channel(1);
        let (events, first) = lock(&rec).subscribe();
        let broken = Arc::new(AtomicBool::new(false));
        let writer = Writer {
            sink,
            rec,
            caps,
            broken: broken.clone(),
        };
        let ping = caps.reattach.then_some(policy.ping);
        Self {
            input,
            audio,
            resync,
            writer: tokio::spawn(writer.run(events, first, pcm, requests, ping)),
            broken,
            heard: Instant::now(),
            silence: caps.reattach.then_some(policy.silence),
        }
    }

    pub(super) async fn finish(mut self) {
        if timeout(Duration::from_secs(1), &mut self.writer)
            .await
            .is_err()
        {
            self.writer.abort();
        }
    }
}
impl Drop for Wire {
    fn drop(&mut self) {
        self.writer.abort();
    }
}

struct Writer {
    sink: SplitSink<WebSocket, Message>,
    rec: Timeline,
    caps: SocketCaps,
    broken: Arc<AtomicBool>,
}

impl Writer {
    async fn run(
        mut self,
        mut events: broadcast::Receiver<Frame>,
        first: Frame,
        mut pcm: mpsc::Receiver<Audio>,
        mut resync: mpsc::Receiver<()>,
        ping: Option<Duration>,
    ) {
        let mut initial = Some(first);
        let mut through = None;
        let mut announced = None;
        let mut heartbeat = ping.map(|every| {
            let mut ticks = tokio::time::interval_at(Instant::now() + every, every);
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            ticks
        });
        loop {
            let frame = if let Some(first) = initial.take() {
                Some(first)
            } else {
                tokio::select! {
                    biased;
                    () = tick(&mut heartbeat) => {
                        if !self.send(Message::Ping(Vec::new().into())).await {
                            break;
                        }
                        None
                    }
                    Some(()) = resync.recv() => Some(lock(&self.rec).snapshot()),
                    event = events.recv() => match event {
                        Ok(frame) if through.is_some_and(|seq| frame.seq <= seq) => continue,
                        Ok(frame) => Some(frame),
                        Err(broadcast::error::RecvError::Lagged(_)) => Some(lock(&self.rec).snapshot()),
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    Some((generation, data)) = pcm.recv() => {
                        if announced.as_ref() != Some(&generation)
                            || lock(&self.rec).current_generation() != Some(generation) {
                            continue;
                        }
                        if !self.send(Message::Binary(data.into())).await {
                            break;
                        }
                        None
                    }
                }
            };
            let Some(mut frame) = frame else { continue };
            {
                let recorder = lock(&self.rec);
                if recorder.stale_frame(frame.scope_revision) {
                    frame = recorder.snapshot();
                }
            }
            match &frame.payload {
                LiveV2Payload::Snapshot(s) => {
                    through = Some(s.through_seq);
                    announced = s
                        .generations
                        .last()
                        .filter(|g| !g.cut)
                        .map(|g| g.output_generation.clone());
                }
                LiveV2Payload::Phase(p) => announced = p.output_generation.clone(),
                _ => {}
            }
            if !self.caps.approval {
                without_approvals(&mut frame.payload);
            }
            let json = serde_json::to_string(&frame).unwrap_or_default();
            if json.is_empty() || json.len() > LIVE_V2_SERVER_MAX_BYTES {
                self.broken.store(true, Ordering::Release);
                break;
            }
            if !self.send(Message::Text(json.into())).await
                || matches!(frame.payload, LiveV2Payload::Closed(_))
            {
                break;
            }
        }
        // Say why before the queue closes, which is what the reader watches.
        drop(pcm);
        let _ = timeout(Duration::from_secs(1), self.sink.close()).await;
    }

    async fn send(&mut self, msg: Message) -> bool {
        matches!(timeout(SEND_TIMEOUT, self.sink.send(msg)).await, Ok(Ok(())))
    }
}

async fn tick(heartbeat: &mut Option<tokio::time::Interval>) {
    match heartbeat {
        Some(ticks) => {
            ticks.tick().await;
        }
        None => std::future::pending().await,
    }
}

fn without_approvals(payload: &mut LiveV2Payload) {
    match payload {
        LiveV2Payload::Work(work) => work.approval = None,
        LiveV2Payload::Snapshot(snapshot) => {
            for job in &mut snapshot.jobs {
                job.approval = None;
            }
        }
        _ => {}
    }
}

/// The next thing the page's socket did. After anything but a message the caller drops the wire.
pub(super) async fn client(wire: &mut Option<Wire>) -> Input {
    let Some(w) = wire else {
        return std::future::pending().await;
    };
    let silent = w.silence.map(|limit| w.heard + limit);
    tokio::select! {
        msg = w.input.next() => match msg {
            Some(Ok(Message::Close(frame))) => match frame {
                Some(frame) if !INTENDED_CLOSE_CODES.contains(&frame.code) => Input::Lost,
                _ => Input::Closed,
            },
            Some(Ok(msg)) => {
                w.heard = Instant::now();
                Input::Message(msg)
            }
            Some(Err(_)) | None => Input::Lost,
        },
        _ = w.audio.closed() => {
            if w.broken.load(Ordering::Acquire) {
                Input::Broken
            } else {
                Input::Lost
            }
        }
        () = async {
            match silent {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        } => Input::Lost,
    }
}
