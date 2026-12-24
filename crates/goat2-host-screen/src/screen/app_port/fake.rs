use super::*;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct FakeCall {
    pub ctx: AppCallCtx,
    pub method: AppMethod,
    pub args: Value,
}

struct State {
    not_ready: Option<(&'static str, &'static str)>,
    scripted: HashMap<AppMethod, VecDeque<Result<AppReply, AppError>>>,
    preflight_batches: VecDeque<Option<Vec<(u64, AppError)>>>,
    bump_target: std::collections::HashSet<AppMethod>,
    calls: Vec<FakeCall>,
    turn_ended_calls: Vec<(String, u64, TurnEndReason)>,
    clipboard_copy_events: Vec<(String, String, bool)>,
    clipboard_owned: std::collections::HashSet<(String, String)>,
    host_cursor_allowed: bool,
    agent_cursor_enabled: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            not_ready: None,
            scripted: HashMap::new(),
            preflight_batches: VecDeque::new(),
            bump_target: std::collections::HashSet::new(),
            calls: Vec::new(),
            turn_ended_calls: Vec::new(),
            clipboard_copy_events: Vec::new(),
            clipboard_owned: std::collections::HashSet::new(),
            host_cursor_allowed: true,
            agent_cursor_enabled: true,
        }
    }
}

/// Answers scripted results per method in order. Unscripted calls succeed with an empty
/// object and Started (effecting methods) or NotSent (reads).
#[derive(Default)]
pub struct FakeApp {
    state: Mutex<State>,
}

impl FakeApp {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_not_ready(&self, code: &'static str, next_step: &'static str) {
        self.state.lock().unwrap().not_ready = Some((code, next_step));
    }

    pub fn set_ready(&self) {
        self.state.lock().unwrap().not_ready = None;
    }

    pub fn push(&self, method: AppMethod, result: Result<AppReply, AppError>) {
        self.state
            .lock()
            .unwrap()
            .scripted
            .entry(method)
            .or_default()
            .push_back(result);
    }

    pub fn reply(&self, method: AppMethod, value: Value, effect: Effect) {
        self.push(
            method,
            Ok(AppReply {
                value,
                effect,
                image: None,
            }),
        );
    }

    pub fn reply_with_image(
        &self,
        method: AppMethod,
        value: Value,
        image: AppImage,
        effect: Effect,
    ) {
        self.push(
            method,
            Ok(AppReply {
                value,
                effect,
                image: Some(image),
            }),
        );
    }

    pub fn fail(&self, method: AppMethod, code: &'static str, effect: Effect) {
        self.push(method, Err(AppError::new(code, "fake app failure", effect)));
    }

    pub fn push_preflight_batch(&self, result: Option<Vec<(u64, AppError)>>) {
        self.state
            .lock()
            .unwrap()
            .preflight_batches
            .push_back(result);
    }

    pub fn calls(&self) -> Vec<FakeCall> {
        self.state.lock().unwrap().calls.clone()
    }

    pub fn turn_ended_calls(&self) -> Vec<(String, u64, TurnEndReason)> {
        self.state.lock().unwrap().turn_ended_calls.clone()
    }

    /// For unscripted calls of this method, answer like a v1 observe that followed a
    /// sheet: the value is the observation, carrying ctx.target_ref with its generation
    /// raised by one (NotSent).
    pub fn bump_target_ref(&self, method: AppMethod) {
        self.state.lock().unwrap().bump_target.insert(method);
    }

    pub fn set_host_cursor_allowed(&self, allowed: bool) {
        self.state.lock().unwrap().host_cursor_allowed = allowed;
    }

    pub fn agent_cursor_enabled(&self) -> bool {
        self.state.lock().unwrap().agent_cursor_enabled
    }

    pub fn clipboard_copy_events(&self) -> Vec<(String, String, bool)> {
        self.state.lock().unwrap().clipboard_copy_events.clone()
    }

    pub fn set_cell_clipboard_owned(&self, thread: &str, cell_id: &str, owned: bool) {
        let key = (thread.to_owned(), cell_id.to_owned());
        let mut state = self.state.lock().unwrap();
        if owned {
            state.clipboard_owned.insert(key);
        } else {
            state.clipboard_owned.remove(&key);
        }
    }
}

#[async_trait]
impl AppEngine for FakeApp {
    async fn readiness(&self, _thread: &ThreadId) -> AppReadiness {
        match &self.state.lock().unwrap().not_ready {
            Some((code, next_step)) => AppReadiness::NotReady { code, next_step },
            None => AppReadiness::Ready,
        }
    }

    fn host_cursor_allowed(&self) -> bool {
        self.state.lock().unwrap().host_cursor_allowed
    }

    fn effective_cursor_enabled(&self) -> bool {
        let state = self.state.lock().unwrap();
        state.host_cursor_allowed && state.agent_cursor_enabled
    }

    async fn set_agent_cursor_enabled(&self, enabled: bool) -> bool {
        let mut state = self.state.lock().unwrap();
        state.agent_cursor_enabled = enabled;
        state.host_cursor_allowed && state.agent_cursor_enabled
    }

    async fn on_turn_ended(&self, session_key: &str, turn_rank: u64, reason: TurnEndReason) {
        self.state.lock().unwrap().turn_ended_calls.push((
            session_key.to_owned(),
            turn_rank,
            reason,
        ));
    }

    async fn begin_cell_clipboard_copy(&self, thread: &ThreadId, cell_id: &str) -> Option<i64> {
        let mut state = self.state.lock().unwrap();
        state
            .clipboard_owned
            .remove(&(thread.as_str().to_owned(), cell_id.to_owned()));
        Some(100)
    }

    async fn finish_cell_clipboard_copy(
        &self,
        thread: &ThreadId,
        cell_id: &str,
        before: Option<i64>,
        succeeded: bool,
    ) {
        let mut state = self.state.lock().unwrap();
        state.clipboard_copy_events.push((
            thread.as_str().to_owned(),
            cell_id.to_owned(),
            succeeded,
        ));
        if succeeded && before.is_some() {
            state
                .clipboard_owned
                .insert((thread.as_str().to_owned(), cell_id.to_owned()));
        }
    }

    async fn cell_owns_clipboard(&self, thread: &ThreadId, cell_id: &str) -> bool {
        self.state
            .lock()
            .unwrap()
            .clipboard_owned
            .contains(&(thread.as_str().to_owned(), cell_id.to_owned()))
    }

    async fn preflight_batch(
        &self,
        _calls: &[(AppCallCtx, AppMethod, Value)],
    ) -> Option<Vec<(u64, AppError)>> {
        self.state
            .lock()
            .unwrap()
            .preflight_batches
            .pop_front()
            .flatten()
    }

    async fn call(
        &self,
        ctx: AppCallCtx,
        method: AppMethod,
        args: Value,
    ) -> Result<AppReply, AppError> {
        let mut state = self.state.lock().unwrap();
        if let Some((code, next_step)) = state.not_ready {
            return Err(AppError::new(code, "app engine not ready", Effect::NotSent)
                .with_next_step(next_step));
        }
        let bumped = state
            .bump_target
            .contains(&method)
            .then(|| ctx.target_ref.clone())
            .flatten()
            .map(|mut reference| {
                let next = reference["generation"].as_u64().unwrap_or(1) + 1;
                reference["generation"] = Value::from(next);
                reference
            });
        state.calls.push(FakeCall { ctx, method, args });
        match state
            .scripted
            .get_mut(&method)
            .and_then(VecDeque::pop_front)
        {
            Some(result) => result,
            None if bumped.is_some() => Ok(AppReply {
                value: serde_json::json!({ "targetRef": bumped }),
                effect: Effect::NotSent,
                image: None,
            }),
            None => Ok(AppReply {
                value: Value::Object(Default::default()),
                effect: if method.is_effecting() {
                    Effect::Started
                } else {
                    Effect::NotSent
                },
                image: None,
            }),
        }
    }
}
