//! The open frames of apps and whose they are, and the tool calls of level 1 apps, which a frame answers. The host has
//! no way to call a shell, so the shell of every open frame waits on the event feed. A call goes to the frame of the
//! thread it comes from.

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
    /// No frame of the app is open there, or it closed before it answered. `handed_out`: it had the call already, so
    /// the call may have done something.
    NotOpen {
        handed_out: bool,
    },
    Timeout,
    /// The app's own refusal.
    Failed {
        code: String,
        message: String,
    },
}

/// Whose a frame of an app is, or whose is meant. One app can have a frame in every thread, each with its own state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPlace<'a> {
    Thread(&'a str),
    /// The Apps page, which belongs to no thread.
    AppsPage,
    /// Of a frame: in a panel without a thread of this host, where no agent reaches it. Of a call: the person's, which
    /// may go to any frame.
    Person,
}

impl AppPlace<'_> {
    fn has(self, frame: &Frame) -> bool {
        match self {
            Self::Thread(thread) => frame.thread.as_deref() == Some(thread),
            Self::AppsPage => frame.is_on_apps_page,
            Self::Person => true,
        }
    }
}

struct Frame {
    app_id: String,
    thread: Option<String>,
    is_on_apps_page: bool,
    /// Since when its thread is archived or deleted.
    orphaned: Option<Instant>,
    opened: u64,
    waits: usize,
    last_wait: Option<Instant>,
    /// Its window ends it, and only waits for what it still stores.
    is_finishing: bool,
    calls: VecDeque<(String, Value)>,
}

impl Frame {
    fn is_open(&self) -> bool {
        self.is_there() && !self.is_finishing
    }

    fn is_there(&self) -> bool {
        self.waits > 0 || (self.last_wait).is_some_and(|at| at.elapsed() < BETWEEN_WAITS)
    }
}

#[derive(Default)]
struct State {
    /// By bridge handle.
    frames: HashMap<String, Frame>,
    /// Calls nobody answered yet.
    waiting: HashMap<String, Waiting>,
    opened: u64,
}

struct Waiting {
    /// The bridge handle of the frame that has to answer.
    handle: String,
    handed_out: bool,
    caller: oneshot::Sender<Result<ToolAnswer, RelayError>>,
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

/// A shell waits on the feed for these frames.
pub(super) struct Wait<'a>(&'a ToolRelay, Vec<String>);

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        for handle in &self.1 {
            if let Some(frame) = state.frames.get_mut(handle) {
                frame.waits -= 1;
                frame.last_wait = Some(Instant::now());
            }
        }
    }
}

/// A call on its way to the frame of `handle`. Dropping it takes the call back.
struct Call<'a> {
    relay: &'a ToolRelay,
    id: String,
    handle: String,
}

impl Drop for Call<'_> {
    fn drop(&mut self) {
        let mut state = self.relay.state();
        state.waiting.remove(&self.id);
        if let Some(frame) = state.frames.get_mut(&self.handle) {
            frame.calls.retain(|(id, _)| *id != self.id);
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

    pub(super) fn opened(&self, handle: &str, app_id: &str, place: AppPlace<'_>) {
        let mut state = self.state();
        state.opened += 1;
        let frame = Frame {
            app_id: app_id.to_owned(),
            thread: match place {
                AppPlace::Thread(thread) => Some(thread.to_owned()),
                AppPlace::AppsPage | AppPlace::Person => None,
            },
            is_on_apps_page: place == AppPlace::AppsPage,
            orphaned: None,
            opened: state.opened,
            waits: 0,
            last_wait: None,
            is_finishing: false,
            calls: VecDeque::new(),
        };
        state.frames.insert(handle.to_owned(), frame);
    }

    pub(super) fn is_open(&self, app_id: &str, place: AppPlace<'_>) -> bool {
        let state = self.state();
        let mut frames = state.frames.values();
        frames.any(|frame| frame.app_id == app_id && place.has(frame) && frame.is_open())
    }

    /// Like [`Self::is_open`], and also while a page finishes.
    pub(super) fn is_there(&self, app_id: &str, place: AppPlace<'_>) -> bool {
        let state = self.state();
        let mut frames = state.frames.values();
        frames.any(|frame| frame.app_id == app_id && place.has(frame) && frame.is_there())
    }

    pub(super) fn finish(&self, handle: &str, is_finishing: bool) {
        if let Some(frame) = self.state().frames.get_mut(handle) {
            frame.is_finishing = is_finishing;
        }
    }

    /// The handles of the frames whose thread has not been `alive` for longer than `grace`.
    pub(super) fn orphans(&self, alive: impl Fn(&str) -> bool, grace: Duration) -> Vec<String> {
        let mut state = self.state();
        let mut alive_now: HashMap<String, bool> = HashMap::new();
        let mut orphans = Vec::new();
        for (handle, frame) in &mut state.frames {
            let Some(thread) = &frame.thread else {
                continue;
            };
            let is_alive = *(alive_now.entry(thread.clone())).or_insert_with(|| alive(thread));
            if is_alive {
                frame.orphaned = None;
            } else if (frame.orphaned.get_or_insert_with(Instant::now)).elapsed() >= grace {
                orphans.push(handle.clone());
            }
        }
        orphans
    }

    /// Forgets the frames whose handle is not `kept`, and ends their open calls.
    pub(super) fn retain(&self, kept: impl Fn(&str) -> bool) {
        let mut state = self.state();
        state.frames.retain(|handle, _| kept(handle));
        for (_, gone) in (state.waiting).extract_if(|_, waiting| !kept(&waiting.handle)) {
            let handed_out = gone.handed_out;
            let _ = gone.caller.send(Err(RelayError::NotOpen { handed_out }));
        }
        drop(state);
        self.wake();
    }

    pub(super) fn wait(&self, handles: Vec<String>) -> Wait<'_> {
        let mut state = self.state();
        for handle in &handles {
            if let Some(frame) = state.frames.get_mut(handle) {
                frame.waits += 1;
            }
        }
        drop(state);
        Wait(self, handles)
    }

    /// The calls the frame of `handle` has not been given yet. `known`: the shell names those it has, and gets every
    /// other one again, because an answer to it can have got lost. Without it each call is handed out once.
    pub(super) fn take(&self, handle: &str, known: Option<&[String]>) -> Vec<Value> {
        let mut state = self.state();
        let Some(frame) = state.frames.get_mut(handle) else {
            return Vec::new();
        };
        let calls: Vec<_> = match known {
            None => std::mem::take(&mut frame.calls).into(),
            Some(known) => {
                let mut calls = frame.calls.clone();
                calls.retain(|(id, _)| !known.contains(id));
                calls.into()
            }
        };
        for (id, _) in &calls {
            if let Some(waiting) = state.waiting.get_mut(id) {
                waiting.handed_out = true;
            }
        }
        calls.into_iter().map(|(_, call)| call).collect()
    }

    /// Hands a call to the frame there is now. The answer comes with the returned future.
    pub(super) fn call(
        &self,
        app_id: &str,
        place: AppPlace<'_>,
        tool: &str,
        args: Value,
        patience: Duration,
    ) -> Result<impl Future<Output = Result<Value, RelayError>> + Send + '_, RelayError> {
        let id = random_hex(16);
        let (caller, answered) = oneshot::channel();
        let mut state = self.state();
        let (handle, frame) = state
            .frames
            .iter_mut()
            .filter(|(_, frame)| frame.app_id == app_id && place.has(frame) && frame.is_open())
            // One whose shell waits right now is there for certain.
            .max_by_key(|(_, frame)| (frame.waits > 0, frame.is_on_apps_page, frame.opened))
            .ok_or(RelayError::NotOpen { handed_out: false })?;
        let event = json!({
            "type": "app_tool_call", "callId": id, "appId": app_id, "tool": tool, "args": args,
        });
        frame.calls.push_back((id.clone(), event));
        let handle = handle.clone();
        let waiting = Waiting {
            handle: handle.clone(),
            handed_out: false,
            caller,
        };
        state.waiting.insert(id.clone(), waiting);
        drop(state);
        let relay = self;
        let call = Call { relay, id, handle };
        self.wake();
        Ok(async move {
            let _call = call;
            match tokio::time::timeout(patience, answered).await {
                Err(_) => Err(RelayError::Timeout),
                Ok(Err(_)) => Err(RelayError::NotOpen { handed_out: true }),
                Ok(Ok(answer)) => match answer? {
                    ToolAnswer::Done(value) => Ok(value),
                    ToolAnswer::Failed { code, message } => {
                        Err(RelayError::Failed { code, message })
                    }
                },
            }
        })
    }

    /// Hands `answer` to the caller; false when nobody waits for it any more.
    pub(super) fn answer(&self, call_id: &str, answer: ToolAnswer) -> bool {
        let waiting = self.state().waiting.remove(call_id);
        waiting.is_some_and(|waiting| waiting.caller.send(Ok(answer)).is_ok())
    }
}
