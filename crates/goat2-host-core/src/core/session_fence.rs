//! Which sessions run behind the Vault fence, and what their fence is worth now.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{RuntimeMode, RuntimeModeKnown, ThreadCard, ThreadId};
use goat2_engine_api::vault_fence::VaultFenceSupport;
use goat2_engine_api::{EngineFactory, ProviderTarget, SessionSpec};

use super::Host;
use crate::projects::vault_fence::{
    self, SessionFence, SessionFenceState, SessionInput, VaultFence, ended_by, is_enforced,
    needs_restart,
};

/// Most threads looked at above one, in case they form a ring.
const MOST_ABOVE: usize = 32;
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
}

impl StartedFence {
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

impl Host {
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
        Ok(state.map(|state| {
            Box::new(StartedFence {
                state,
                is_full_access,
            })
        }))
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

    /// Whether an agent behind the fence made this thread, or one above it.
    fn was_started_by_fenced(&self, thread: &ThreadId) -> bool {
        let above = |card: &ThreadCard| {
            let parent = card.parent.as_ref().map(|parent| parent.thread_id.clone());
            let launcher = (card.launched_by.as_ref())
                .map(|launcher| ThreadId::new(launcher.thread_id.as_str()));
            parent.or(launcher)
        };
        let mut next = self.inner.store.card(thread).as_ref().and_then(above);
        for _ in 0..MOST_ABOVE {
            let Some(card) = next.as_ref().and_then(|id| self.inner.store.card(id)) else {
                return false;
            };
            if self.card_runs_fenced(&card) {
                return true;
            }
            next = above(&card);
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

    /// Whether `thread` runs behind the fence now, or will when it starts. For work that a fenced agent gives it.
    pub async fn thread_runs_fenced(&self, thread: &ThreadId) -> bool {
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
}
