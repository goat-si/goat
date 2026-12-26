//! Which sessions run behind the Vault fence, and what their fence is worth now.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use goat2_contracts::{RuntimeMode, RuntimeModeKnown, ThreadCard, ThreadId};
use goat2_engine_api::vault_fence::{VaultFenceSupport, hold_for_install, installed, is_fenced};
use goat2_engine_api::{EngineFactory, ProviderTarget, SessionSpec};

use tokio::sync::oneshot;

use super::Host;
use super::actor::Msg;
use crate::projects::vault_fence::{
    self, FenceStatus, FenceUnavailable, FenceWatch, FencedServers, SessionFence,
    SessionFenceState, SessionInput, VaultFence, ended_by, has_fenced_servers, is_enforced,
    needs_restart, session_status,
};

/// Keeps everything from starting behind the fence while an update switches links.
static SWITCH: Mutex<Option<oneshot::Sender<()>>> = Mutex::new(None);
/// How long sessions get to end before the update hears that they did not.
const END_LIMIT: Duration = Duration::from_secs(30);
/// An updater that died never says that it is done.
const SWITCH_LIMIT: Duration = Duration::from_secs(120);
const UPDATING: &str =
    "GOAT is being updated, and this session's Vault fence would not hold any more";

/// The links are switched, or stay as they are.
pub fn switch_is_done() {
    *SWITCH.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Most threads looked at above one, in case they form a ring.
const MOST_ABOVE: usize = 32;
/// As many as the contract allows.
const MOST_GAPS: usize = 32;
const STARTED_BY_FENCED: &str = "The Vault fence is on, and an agent behind it started this thread. So the thread has to run behind it too, which works \
     with Codex in full access. Choose those, or turn the Vault fence off";

fn is_full_access(mode: &RuntimeMode) -> bool {
    *mode == RuntimeModeKnown::FullAccess.into()
}

/// What a session was started with.
#[derive(Debug, Clone)]
pub struct StartedFence {
    state: SessionFenceState,
    is_full_access: bool,
    /// Its MCP servers behind the fence, when it is not itself.
    servers: Option<Arc<FencedServers>>,
}

impl StartedFence {
    pub fn new(state: SessionFenceState, is_full_access: bool) -> Self {
        Self {
            state,
            is_full_access,
            servers: None,
        }
    }

    pub(crate) fn with_servers(
        mut self: Box<Self>,
        servers: Option<Arc<FencedServers>>,
    ) -> Box<Self> {
        self.servers = servers;
        self
    }

    /// Whether the session has to end before its next turn, which would be in `mode`. `started` is None without the setting.
    pub(crate) fn is_outdated(started: Option<&Self>, mode: &RuntimeMode) -> bool {
        let is_on = goat2_engine_api::vault_fence::active().is_some();
        let Some(started) = started else {
            return is_on;
        };
        vault_fence::current().is_none()
            || (is_on && started.is_full_access != is_full_access(mode))
            || needs_restart(&started.state)
            || ended_by(&started.state).is_some()
    }
}

/// The threads of this machine from which a new one gets its first text. A fork gets none, and one that an agent makes names it as
/// its parent.
pub(crate) fn makers_of(
    parent: Option<&goat2_contracts::ParentRef>,
    launched_by: Option<&goat2_contracts::LaunchLineage>,
    side_chat_of: Option<&ThreadId>,
) -> Vec<ThreadId> {
    let launcher = launched_by.filter(|launcher| launcher.environment_id.is_none());
    let launcher = launcher.map(|launcher| ThreadId::new(launcher.thread_id.as_str()));
    let parent = parent.map(|parent| parent.thread_id.clone());
    (parent.into_iter())
        .chain(launcher)
        .chain(side_chat_of.cloned())
        .collect()
}

impl Host {
    /// Whether `thread` may go on with `account` although no person chose that: not when its fence would be gone there.
    pub async fn may_move_alone(&self, thread: &ThreadId, account: &str) -> bool {
        if goat2_engine_api::vault_fence::active().is_none() || !self.needs_fence(thread).await {
            return true;
        }
        let (host, account) = (self.clone(), account.to_owned());
        let asked = tokio::task::spawn_blocking(move || {
            let found = host.inner.providers.factory_for_start(&account);
            found.is_ok_and(|(factory, target, _)| {
                factory.vault_fence_support(&target) == VaultFenceSupport::Supported
            })
        });
        asked.await.unwrap_or(false)
    }

    /// [Self::thread_runs_fenced] or [Self::is_unknown].
    async fn needs_fence(&self, thread: &ThreadId) -> bool {
        let card = self.inner.store.card(thread);
        card.is_some_and(|card| self.is_unknown(&card)) || self.thread_runs_fenced(thread).await
    }

    /// Whether a thread in full access has an account that cannot start now, so that nobody can say whether it ran fenced.
    fn is_unknown(&self, card: &ThreadCard) -> bool {
        let account = card.engine.provider_instance_id.as_str();
        is_full_access(&card.engine.runtime_mode)
            && self.inner.providers.factory_for_start(account).is_err()
    }

    /// Decide how the session of `spec` starts and tell its driver. None without the setting. An error is a reason for the
    /// person, and then it does not start.
    pub(crate) async fn fence_session(
        &self,
        spec: &mut SessionSpec,
        factory: &Arc<dyn EngineFactory>,
    ) -> Result<Option<Box<StartedFence>>, String> {
        spec.vault_fence = None;
        // Taken here, because a fence of a test is only seen on its own thread.
        let Some(fence) = vault_fence::current() else {
            return Ok(None);
        };
        let (host, factory, asked) = (self.clone(), factory.clone(), spec.clone());
        let decided =
            tokio::task::spawn_blocking(move || host.decide_fence(&fence, &asked, &*factory));
        let answer = (decided.await).map_err(|error| error.to_string())??;
        if let SessionFence::Request { request, .. } = &answer {
            spec.vault_fence = Some(request.clone());
        }
        let is_full_access = is_full_access(&spec.engine.runtime_mode);
        let state = answer.state(spec.process_generation);
        if cfg!(target_os = "linux")
            && let Some(state) = &state
        {
            self.end_after_an_update(&spec.thread_id, state);
        }
        Ok(state.map(|state| Box::new(StartedFence::new(state, is_full_access))))
    }

    /// Something else than GOAT's own updater may switch the links, which takes a part of the fence away on Linux.
    fn end_after_an_update(&self, thread: &ThreadId, state: &SessionFenceState) {
        let Some(mut watch) = FenceWatch::of(state) else {
            return;
        };
        let (host, thread) = (self.clone(), thread.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if host.is_shutting_down() {
                    return;
                }
                let look = move || (watch.ended_by(), watch);
                let Ok((Ok(ended), same)) = tokio::task::spawn_blocking(look).await else {
                    return;
                };
                if ended == Some(FenceUnavailable::InstallChanged) {
                    host.end_session(&thread).await;
                    return;
                }
                watch = same;
            }
        });
    }

    async fn end_session(&self, thread: &ThreadId) {
        let (reply, answer) = oneshot::channel();
        if self.send_if_live(thread, Msg::ForceStop(UPDATING.to_owned(), None, reply)) {
            let _ = tokio::time::timeout(END_LIMIT, answer).await;
        }
    }

    /// End everything behind the fence and let nothing start there until [switch_is_done]. False when something still runs.
    pub async fn end_fenced_sessions(&self) -> bool {
        let Some(fence) = installed() else {
            return true;
        };
        let deadline = tokio::time::Instant::now() + END_LIMIT;
        // Nothing has to end when nothing runs behind it.
        let mut hold = hold_for_install(&*fence, Duration::ZERO).await;
        while hold.is_none() {
            let threads: Vec<ThreadId> = (self.sessions_table().lock())
                .unwrap_or_else(PoisonError::into_inner)
                .keys()
                .filter(|one| is_fenced(one.as_str()) || has_fenced_servers(one.as_str()))
                .cloned()
                .collect();
            let ends = threads.iter().map(|thread| self.end_session(thread));
            // Commands that agents left in the background count as well, and nothing else ends them.
            let ends = async {
                futures_util::future::join_all(ends).await;
                self.bg_processes().shutdown_all().await;
            };
            let _ = tokio::time::timeout_at(deadline, ends).await;
            hold = hold_for_install(&*fence, Duration::from_secs(2)).await;
            // One that was about to start may be there now.
            if hold.is_none() && tokio::time::Instant::now() >= deadline {
                return false;
            }
        }
        let (done, is_done) = oneshot::channel();
        // An earlier switch that is still held ends here.
        *SWITCH.lock().unwrap_or_else(PoisonError::into_inner) = Some(done);
        tokio::spawn(async move {
            let _ = tokio::time::timeout(SWITCH_LIMIT, is_done).await;
            drop(hold);
        });
        true
    }

    fn decide_fence(
        &self,
        fence: &Arc<VaultFence>,
        spec: &SessionSpec,
        factory: &dyn EngineFactory,
    ) -> Result<SessionFence, String> {
        use goat2_engine_api::vault_fence::HostFence;
        let target = spec.instance.as_ref();
        let support = target.map_or(VaultFenceSupport::Unsupported, |target| {
            factory.vault_fence_support(target)
        });
        // The driver of a session without the fence claims its homes itself.
        let homes = match (support, target) {
            (VaultFenceSupport::Supported, Some(target)) => factory.account_files(target)?.paths,
            _ => Vec::new(),
        };
        let engine = &spec.engine;
        let more = engine.additional_workspace_roots.iter().flatten();
        let workspaces: Vec<PathBuf> = std::iter::once(&engine.cwd)
            .chain(more)
            .map(PathBuf::from)
            .collect();
        let answer = fence.for_session(&SessionInput {
            thread: spec.thread_id.as_str(),
            mode: &engine.runtime_mode,
            support,
            program: None,
            arguments: &[],
            provider_homes: &homes,
            workspaces: &workspaces,
            delivered: &[],
        });
        match answer {
            SessionFence::Refuse(refusal) => Err(refusal.to_string()),
            SessionFence::Unavailable(_) if fence.holds_back() => {
                let refusal =
                    target.and_then(|target| fence.account_refusal(target.instance_id.as_str()));
                if let Some(refusal) = refusal {
                    return Err(refusal.to_string());
                }
                if self.was_started_by_fenced(&spec.thread_id) {
                    return Err(STARTED_BY_FENCED.to_owned());
                }
                Ok(answer)
            }
            _ => Ok(answer),
        }
    }

    /// Where it is written that an agent behind the fence made a thread. No agent can write there, and it goes with the thread.
    fn maker_note(&self, thread: &ThreadId) -> PathBuf {
        let threads = self.inner.opts.data_dir.join("threads");
        threads
            .join(thread.as_str())
            .join("made-behind-vault-fence")
    }

    /// Whether one of `makers` runs behind the fence, will when it starts, or was made there itself.
    pub(crate) fn is_one_behind_fence(&self, makers: &[ThreadId]) -> bool {
        let is_behind = |maker: &ThreadId| {
            let card = || self.inner.store.card(maker);
            self.maker_note(maker).exists()
                || card().is_some_and(|card| self.card_runs_fenced(&card) || self.is_unknown(&card))
        };
        installed().is_some() && makers.iter().any(is_behind)
    }

    /// Write down that an agent behind the fence made the new `thread`. The maker can have another access mode, or be gone, when
    /// the thread starts.
    pub(crate) fn note_made_behind(&self, thread: &ThreadId) {
        if let Err(error) = std::fs::write(self.maker_note(thread), b"") {
            tracing::warn!(%thread, %error, "not written down that an agent behind the Vault fence made this thread");
        }
    }

    /// Whether an agent behind the fence made this thread, or one above it.
    fn was_started_by_fenced(&self, thread: &ThreadId) -> bool {
        if self.maker_note(thread).exists() {
            return true;
        }
        let above = |thread: &ThreadId| {
            self.inner.store.card(thread).map_or_else(Vec::new, |card| {
                makers_of(
                    card.parent.as_ref(),
                    card.launched_by.as_ref(),
                    card.side_chat_of.as_ref(),
                )
            })
        };
        let mut next = above(thread);
        for _ in 0..MOST_ABOVE {
            // One that is gone was behind the fence only if the note says so.
            let Some(id) = next.pop() else {
                return false;
            };
            let card = self.inner.store.card(&id);
            if card.is_some_and(|card| self.card_runs_fenced(&card) || self.is_unknown(&card)) {
                return true;
            }
            next.extend(above(&id));
        }
        true
    }

    fn card_runs_fenced(&self, card: &ThreadCard) -> bool {
        let runs_there = |factory: Arc<dyn EngineFactory>, target: ProviderTarget| {
            factory.vault_fence_support(&target) == VaultFenceSupport::Supported
        };
        goat2_engine_api::vault_fence::is_fenced(card.id.as_str())
            || (is_full_access(&card.engine.runtime_mode)
                && (self.inner.providers)
                    .factory_for_start(card.engine.provider_instance_id.as_str())
                    .is_ok_and(|(factory, target, _)| runs_there(factory, target)))
    }

    /// [StartedFence::is_outdated] for a session that runs or was just started, and whether it runs without the fence although an
    /// agent behind it made the thread. Then the next start is refused with the reason.
    pub(crate) async fn is_fence_outdated(
        &self,
        thread: &ThreadId,
        started: Option<&StartedFence>,
        mode: &RuntimeMode,
    ) -> bool {
        if StartedFence::is_outdated(started, mode) {
            return true;
        }
        if goat2_engine_api::vault_fence::active().is_none() || is_fenced(thread.as_str()) {
            return false;
        }
        let (host, thread) = (self.clone(), thread.clone());
        let asked = tokio::task::spawn_blocking(move || host.was_started_by_fenced(&thread));
        asked.await.unwrap_or(true)
    }

    /// Whether `thread` runs behind the fence now, or will when it starts. For work that a fenced agent gives it.
    pub async fn thread_runs_fenced(&self, thread: &ThreadId) -> bool {
        // A turn that runs goes on as it began, whatever the thread is set to now.
        let is_in_a_turn = (self.runtime_of(thread))
            .is_some_and(|now| now.session_alive && now.active_run.is_some());
        if is_in_a_turn {
            return is_fenced(thread.as_str());
        }
        let Some(card) = self.inner.store.card(thread) else {
            return false;
        };
        let host = self.clone();
        let asked = tokio::task::spawn_blocking(move || host.card_runs_fenced(&card));
        asked.await.unwrap_or(false)
    }

    /// Whether the session of `thread` runs behind a fence that holds in full, right now.
    pub async fn vault_fence_enforced(&self, thread: &ThreadId) -> bool {
        let Some(runtime) = self.runtime_of(thread).filter(|now| now.session_alive) else {
            return false;
        };
        let Some(started) = runtime.vault_fence else {
            return false;
        };
        let is_on = self.inner.settings.get().vault_fence_enabled;
        let generation = runtime.process_generation;
        let asked = tokio::task::spawn_blocking(move || is_enforced(&started.state, generation));
        is_on && asked.await.unwrap_or(false)
    }

    /// What the windows of this host show about the fence. None where it cannot be turned on.
    pub async fn vault_fence_status(&self) -> Option<goat2_contracts::VaultFenceHostStatus> {
        if !vault_fence::is_offered() {
            return None;
        }
        let mut status = goat2_contracts::VaultFenceHostStatus::default();
        if !self.inner.settings.get().vault_fence_enabled {
            return Some(status);
        }
        let sessions: Vec<(ThreadId, Option<StartedFence>, u64)> = (self.sessions_table().lock())
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .filter_map(|thread| {
                let now = self.runtime_of(thread).filter(|now| now.session_alive)?;
                let fence = now.vault_fence.map(|fence| *fence);
                Some((thread.clone(), fence, now.process_generation))
            })
            .collect();
        let store = self.inner.store.clone();
        let asked = tokio::task::spawn_blocking(move || {
            for (thread_id, started, generation) in sessions {
                // It started while the setting was off, and goes on without the fence until it starts again.
                let before = FenceStatus::Unavailable {
                    reason: FenceUnavailable::ModeChanged,
                };
                let now = started.map_or(before, |fence| session_status(&fence.state, generation));
                match now {
                    FenceStatus::Enforced => status.enforced += 1,
                    FenceStatus::Unavailable { reason }
                        if status.not_enforced.len() < MOST_GAPS =>
                    {
                        let message = reason.remediation().to_owned();
                        let title = store.card(&thread_id).map(|card| card.title);
                        status.not_enforced.push(goat2_contracts::VaultFenceGap {
                            thread_id,
                            title: title.unwrap_or_default(),
                            message,
                        });
                    }
                    FenceStatus::Unavailable { .. } | FenceStatus::Bypassed => {}
                }
            }
            status
                .not_enforced
                .sort_by(|a, b| a.thread_id.as_str().cmp(b.thread_id.as_str()));
            status
        });
        asked.await.ok()
    }
}
