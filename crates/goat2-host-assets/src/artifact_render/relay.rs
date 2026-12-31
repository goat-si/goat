//! Tool calls of level 1 apps, answered by an open frame. The host has no way to call a shell, so the
//! shell of every open frame waits on the event feed, and a call goes to the frame opened last.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use goat2_host_kit::primitives::random_hex;
use serde_json::{Value, json};
use tokio::sync::{oneshot, watch};

/// How long a frame counts as open after its shell's last wait ended: the time to ask again.
const BETWEEN_WAITS: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq)]
pub enum ToolAnswer {
    Done(Value),
    Failed { code: String, message: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum RelayError {
    /// No frame of the app is open, or it closed before it answered.
    NotOpen,
    Timeout,
    /// The app's own refusal.
    Failed {
        code: String,
        message: String,
    },
}

struct Frame {
    app_id: String,
    opened: u64,
    waits: usize,
    last_wait: Option<Instant>,
    calls: VecDeque<(String, Value)>,
}

impl Frame {
    fn is_open(&self) -> bool {
        self.waits > 0 || (self.last_wait).is_some_and(|at| at.elapsed() < BETWEEN_WAITS)
    }
}

#[derive(Default)]
struct State {
    /// By bridge handle.
    frames: HashMap<String, Frame>,
    /// Calls nobody answered yet: the frame that has to, and who waits.
    waiting: HashMap<String, (String, oneshot::Sender<ToolAnswer>)>,
    opened: u64,
}

pub(super) struct ToolRelay {
    state: Mutex<State>,
    wake: watch::Sender<()>,
}

impl Default for ToolRelay {
    fn default() -> Self {
        Self {
            state: Mutex::default(),
            wake: watch::Sender::new(()),
        }
    }
}

/// A shell waits on the feed for one frame.
pub(super) struct Wait<'a>(&'a ToolRelay, &'a str);

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if let Some(frame) = self.0.state().frames.get_mut(self.1) {
            frame.waits -= 1;
            frame.last_wait = Some(Instant::now());
        }
    }
}

/// Takes the call back when its caller stops waiting.
struct Call<'a>(&'a ToolRelay, String);

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        if let Some((frame, _)) = state.waiting.remove(&self.1)
            && let Some(frame) = state.frames.get_mut(&frame)
        {
            frame.calls.retain(|(id, _)| *id != self.1);
        }
    }
}

impl ToolRelay {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Lets every waiting shell look again.
    pub(super) fn wake(&self) {
        self.wake.send_replace(());
    }

    pub(super) fn watch(&self) -> watch::Receiver<()> {
        self.wake.subscribe()
    }

    pub(super) fn opened(&self, handle: &str, app_id: &str) {
        let mut state = self.state();
        state.opened += 1;
        let frame = Frame {
            app_id: app_id.to_owned(),
            opened: state.opened,
            waits: 0,
            last_wait: None,
            calls: VecDeque::new(),
        };
        state.frames.insert(handle.to_owned(), frame);
    }

    pub(super) fn is_open(&self, app_id: &str) -> bool {
        let state = self.state();
        let mut frames = state.frames.values();
        frames.any(|frame| frame.app_id == app_id && frame.is_open())
    }

    /// Forgets the frames whose handle is not `kept`. Their open calls end as [RelayError::NotOpen].
    pub(super) fn retain(&self, kept: impl Fn(&str) -> bool) {
        let mut state = self.state();
        state.frames.retain(|handle, _| kept(handle));
        state.waiting.retain(|_, (handle, _)| kept(handle));
        drop(state);
        self.wake();
    }

    pub(super) fn wait<'a>(&'a self, handle: &'a str) -> Wait<'a> {
        if let Some(frame) = self.state().frames.get_mut(handle) {
            frame.waits += 1;
        }
        Wait(self, handle)
    }

    /// The calls the frame of `handle` has not been given yet.
    pub(super) fn take(&self, handle: &str) -> Vec<Value> {
        let mut state = self.state();
        let calls = state
            .frames
            .get_mut(handle)
            .map(|f| std::mem::take(&mut f.calls));
        calls.into_iter().flatten().map(|(_, call)| call).collect()
    }

    pub(super) async fn call(
        &self,
        app_id: &str,
        tool: &str,
        args: Value,
        patience: Duration,
    ) -> Result<Value, RelayError> {
        let call_id = random_hex(16);
        let (answer, answered) = oneshot::channel();
        {
            let mut state = self.state();
            let (handle, frame) = state
                .frames
                .iter_mut()
                .filter(|(_, frame)| frame.app_id == app_id && frame.is_open())
                // One whose shell waits right now is there for certain.
                .max_by_key(|(_, frame)| (frame.waits > 0, frame.opened))
                .ok_or(RelayError::NotOpen)?;
            let event = json!({
                "type": "app_tool_call", "callId": call_id, "appId": app_id, "tool": tool, "args": args,
            });
            frame.calls.push_back((call_id.clone(), event));
            let handle = handle.clone();
            state.waiting.insert(call_id.clone(), (handle, answer));
        }
        let _call = Call(self, call_id);
        self.wake();
        match tokio::time::timeout(patience, answered).await {
            Err(_) => Err(RelayError::Timeout),
            Ok(Err(_)) => Err(RelayError::NotOpen),
            Ok(Ok(ToolAnswer::Done(value))) => Ok(value),
            Ok(Ok(ToolAnswer::Failed { code, message })) => {
                Err(RelayError::Failed { code, message })
            }
        }
    }

    /// Hands `answer` to the caller; false when nobody waits for it any more.
    pub(super) fn answer(&self, call_id: &str, answer: ToolAnswer) -> bool {
        let waiting = self.state().waiting.remove(call_id);
        waiting.is_some_and(|(_, caller)| caller.send(answer).is_ok())
    }
}
