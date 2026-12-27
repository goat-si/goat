//! Read model-specific options in the disposable registry probe session.
//! See v1 modelDiscovery.ts:33-91 and learnedModelOptions.ts:205-246.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::ProviderOptionDescriptor;
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout, timeout_at};

use super::super::models::{
    LiveConfiguration, PROBE_SUCCESS_TTL_MS, ProbeModel, current_model_options,
    flatten_select_choices, normalize_live_configuration,
};
use super::{AcpSession, ProbeConfig, bounded_agent_version, live_modes};
use crate::flavor::ConfigWrite;
use crate::wire::{config_option_id, find_model_config_option};

const BATCH_SIZE: usize = 24;
const BATCH_TIMEOUT: Duration = Duration::from_secs(30);
const RESTORE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_MARGIN: Duration = Duration::from_secs(2);
const AUTO_TOTAL: Duration = Duration::from_secs(10);
const AUTO_STEP: Duration = Duration::from_secs(3);
const MAX_CONSECUTIVE_TIMEOUT_PASSES: u8 = 1;

type Learned = BTreeMap<String, Vec<ProviderOptionDescriptor>>;

#[derive(Debug, Default, PartialEq)]
struct Catalog {
    version: Option<String>,
    registry_version: Option<String>,
    models: Vec<ProbeModel>,
    current: String,
}

#[derive(Debug, Default)]
struct Sweep {
    catalog: Catalog,
    remaining: VecDeque<String>,
    learned: Learned,
    completed: Option<Instant>,
    follow_up: bool,
    continuing: bool,
    consecutive_timeouts: u8,
}

/// One provider binding's in-memory options. The host serializes probes, so a pass
/// owns the sweep while awaiting the agent and never holds a lock across an RPC.
#[derive(Debug)]
pub struct ModelDiscovery {
    sweep: Mutex<Sweep>,
    restoring: Arc<Semaphore>,
}

impl Default for ModelDiscovery {
    fn default() -> Self {
        Self {
            sweep: Mutex::new(Sweep::default()),
            restoring: Arc::new(Semaphore::new(1)),
        }
    }
}

impl ModelDiscovery {
    fn lock(&self) -> MutexGuard<'_, Sweep> {
        self.sweep.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn clear(&self) {
        *self.lock() = Sweep::default();
    }

    /// Wait until any cancellation-triggered restoration finishes restoring the agent's model.
    pub async fn wait_for_restore(&self) {
        let _ = self.restoring.acquire().await;
    }

    /// Signal each progressing, incomplete pass once, after the probe has closed.
    pub fn take_follow_up(&self) -> bool {
        let mut sweep = self.lock();
        if !std::mem::take(&mut sweep.follow_up) {
            return false;
        }
        sweep.continuing = true;
        true
    }

    fn begin(&self, catalog: Catalog) -> Option<Sweep> {
        let mut sweep = std::mem::take(&mut *self.lock());
        if sweep.catalog != catalog {
            // Never restart an automatic chain on a changing catalog.
            if sweep.continuing {
                return None;
            }
            sweep = Sweep {
                catalog,
                ..Sweep::default()
            };
        }
        sweep.continuing = false;
        sweep.follow_up = false;
        if sweep.remaining.is_empty()
            && sweep
                .completed
                .is_none_or(|at| at.elapsed() >= Duration::from_millis(PROBE_SUCCESS_TTL_MS))
        {
            sweep.remaining = sweep
                .catalog
                .models
                .iter()
                .filter(|m| m.reasoning_effort.is_none() && m.id != sweep.catalog.current)
                .map(|m| m.id.clone())
                .collect();
            sweep.completed = None;
            sweep.consecutive_timeouts = 0;
        }
        Some(sweep)
    }
}

impl Sweep {
    /// Explicit requests get a deadline per batch. Automatic discovery shares one
    /// deadline across all switches and yields to the host between batches.
    async fn run<F: Future<Output = Option<Vec<ProviderOptionDescriptor>>>>(
        &mut self,
        automatic: Option<Duration>,
        limit: usize,
        mut select: impl FnMut(String, bool) -> F,
    ) {
        let mut deadline = Instant::now() + automatic.unwrap_or(BATCH_TIMEOUT);
        let mut attempted = 0usize;
        let mut answered = false;
        let mut timed_out = false;
        while attempted < limit && !self.remaining.is_empty() {
            let now = Instant::now();
            let until = if automatic.is_some() {
                // Leave a full step for the next model whenever we can defer it.
                let minimum = if attempted == 0 {
                    Duration::from_secs(1)
                } else {
                    AUTO_STEP
                };
                if deadline.saturating_duration_since(now) < minimum {
                    break;
                }
                deadline.min(now + AUTO_STEP)
            } else {
                if attempted.is_multiple_of(BATCH_SIZE) {
                    deadline = now + BATCH_TIMEOUT;
                }
                deadline
            };
            let Some(model) = self.remaining.pop_front() else {
                break;
            };
            attempted += 1;
            self.learned.remove(&model);
            match timeout_at(until, select(model.clone(), false)).await {
                Ok(Some(options)) => {
                    self.learned.insert(model, options);
                    answered = true;
                    self.consecutive_timeouts = 0;
                }
                Ok(None) => {
                    // A refused or unconfirmed switch has no options, but the agent
                    // answered and the queue advanced past this model.
                    answered = true;
                    self.consecutive_timeouts = 0;
                }
                Err(_) => {
                    timed_out = true;
                    break;
                }
            }
        }
        if attempted == 0 {
            return;
        }
        // A timed-out switch can still land. Always resend the original outside
        // the discovery timeout, even when the client thinks it is current.
        let restored = timeout(RESTORE_TIMEOUT, select(self.catalog.current.clone(), true)).await;
        if !matches!(restored, Ok(Some(_))) {
            return;
        }
        if answered {
            if self.remaining.is_empty() {
                self.completed = Some(Instant::now());
            } else {
                self.follow_up = true;
            }
        } else if timed_out {
            self.consecutive_timeouts = self.consecutive_timeouts.saturating_add(1);
            if self.consecutive_timeouts <= MAX_CONSECUTIVE_TIMEOUT_PASSES
                && !self.remaining.is_empty()
            {
                self.follow_up = true;
            }
        }
    }
}

struct RestoreGuard {
    session: AcpSession,
    config_id: String,
    original: String,
    armed: bool,
    close_on_drop: bool,
    restoring: Option<Arc<Semaphore>>,
}

impl Drop for RestoreGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let session = self.session.clone_session();
        let config_id = std::mem::take(&mut self.config_id);
        let original = std::mem::take(&mut self.original);
        let close_on_drop = self.close_on_drop;
        let permit = self
            .restoring
            .as_ref()
            .and_then(|semaphore| Arc::clone(semaphore).try_acquire_owned().ok());
        handle.spawn(async move {
            use goat2_engine_api::EngineSession;
            let _permit = permit;
            let _ = timeout(
                RESTORE_TIMEOUT,
                select_model(&session, &config_id, original, true),
            )
            .await;
            if close_on_drop {
                let _ = session
                    .delete_session(super::super::PROBE_SESSION_DELETE_TIMEOUT)
                    .await;
                if timeout(CLOSE_MARGIN, session.shutdown()).await.is_err() {
                    session.kill_now();
                }
            }
        });
    }
}

async fn select_model(
    session: &AcpSession,
    id: &str,
    model: String,
    restore: bool,
) -> Option<Vec<ProviderOptionDescriptor>> {
    let mut write = ConfigWrite::new(id, &model);
    if restore {
        write = write.resend_current();
    }
    session.set_config_option(&write).await.ok()?;
    let setup = session.session_setup();
    let modes = live_modes(&setup);
    let live = normalize_live_configuration(&setup.config_options, modes.as_ref(), None, true);
    let (reported, options) = current_model_options(&live)?;
    (reported == model).then_some(options)
}

/// Discover explicitly requested models in priority order, then restore the original.
pub async fn discover_model_options(
    session: &AcpSession,
    original: Option<&str>,
    requested: &[String],
) -> Learned {
    discover_model_options_inner(session, original, requested, false).await
}

pub(super) async fn discover_model_options_for_probe(
    session: &AcpSession,
    original: Option<&str>,
    requested: &[String],
) -> Learned {
    discover_model_options_inner(session, original, requested, true).await
}

async fn discover_model_options_inner(
    session: &AcpSession,
    original: Option<&str>,
    requested: &[String],
    close_on_drop: bool,
) -> Learned {
    let setup = session.session_setup();
    let (Some(option), Some(original)) =
        (find_model_config_option(&setup.config_options), original)
    else {
        return Learned::new();
    };
    let Some(id) = config_option_id(option) else {
        return Learned::new();
    };
    let mut offered: HashSet<_> = flatten_select_choices(option)
        .into_iter()
        .map(|c| c.value)
        .collect();
    let mut sweep = Sweep::default();
    sweep.catalog.current = original.to_owned();
    sweep.remaining = requested
        .iter()
        .filter(|m| *m != original && offered.remove(*m))
        .cloned()
        .collect();
    let mut guard = RestoreGuard {
        session: session.clone_session(),
        config_id: id.to_owned(),
        original: original.to_owned(),
        armed: false,
        close_on_drop,
        restoring: None,
    };
    sweep
        .run(None, usize::MAX, |model, restore| {
            if !restore {
                guard.armed = true;
            }
            select_model(session, id, model, restore)
        })
        .await;
    guard.armed = false;
    sweep.learned
}

pub(super) async fn automatic(
    session: &AcpSession,
    live: &LiveConfiguration,
    version: Option<String>,
    config: &ProbeConfig,
    deadline: Instant,
) -> Learned {
    let setup = session.session_setup();
    let id = find_model_config_option(&setup.config_options).and_then(config_option_id);
    let local = ModelDiscovery::default();
    let state = config.model_discovery.as_deref().unwrap_or(&local);
    let (Some(id), Some(original)) = (id, live.current_model_id.as_ref()) else {
        state.clear();
        return Learned::new();
    };
    let Some(mut sweep) = state.begin(Catalog {
        version,
        registry_version: bounded_agent_version(config.registry_version.as_deref()),
        models: live.models.clone(),
        current: original.clone(),
    }) else {
        return Learned::new();
    };
    let reserve = RESTORE_TIMEOUT + super::super::PROBE_SESSION_DELETE_TIMEOUT + CLOSE_MARGIN;
    let budget = deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(reserve)
        .min(AUTO_TOTAL);
    // Standalone probes have no host to resume them, so use their entire time budget.
    let limit = if config.model_discovery.is_some() {
        BATCH_SIZE
    } else {
        usize::MAX
    };
    let mut guard = RestoreGuard {
        session: session.clone_session(),
        config_id: id.to_owned(),
        original: original.clone(),
        armed: false,
        close_on_drop: true,
        restoring: Some(Arc::clone(&state.restoring)),
    };
    sweep
        .run(Some(budget), limit, |model, restore| {
            if !restore {
                guard.armed = true;
            }
            select_model(session, id, model, restore)
        })
        .await;
    guard.armed = false;
    let learned = sweep.learned.clone();
    *state.lock() = sweep;
    learned
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::sleep;

    fn catalog() -> Catalog {
        Catalog {
            current: "claude".into(),
            models: (0..50)
                .map(|i| ProbeModel {
                    id: format!("model-{i}"),
                    name: i.to_string(),
                    short_name: None,
                    sub_provider: None,
                    context_window_tokens: None,
                    description: None,
                    reasoning_effort: None,
                    speeds: None,
                })
                .collect(),
            ..Catalog::default()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn shared_deadline_resumes_without_repeating_and_expires() {
        let state = ModelDiscovery::default();
        let mut seen = Vec::new();
        let mut restores = 0;
        loop {
            let mut sweep = state.begin(catalog()).unwrap();
            let started = Instant::now();
            sweep
                .run(Some(AUTO_TOTAL), BATCH_SIZE, |model, restore| {
                    if restore {
                        assert_eq!(model, "claude");
                        restores += 1;
                    } else {
                        seen.push(model);
                    }
                    async move {
                        if !restore {
                            sleep(Duration::from_millis(500)).await;
                        }
                        Some(vec![])
                    }
                })
                .await;
            assert!(started.elapsed() <= AUTO_TOTAL);
            assert_eq!(sweep.learned.len(), seen.len());
            *state.lock() = sweep;
            assert!(restores <= 5);
            if !state.take_follow_up() {
                break;
            }
            assert!(!state.take_follow_up());
        }
        assert!(restores > 2);
        assert_eq!(
            seen,
            catalog()
                .models
                .into_iter()
                .map(|m| m.id)
                .collect::<Vec<_>>()
        );
        let cached = state.begin(catalog()).unwrap();
        assert!(cached.remaining.is_empty());
        *state.lock() = cached;
        tokio::time::advance(Duration::from_millis(PROBE_SUCCESS_TTL_MS)).await;
        assert_eq!(state.begin(catalog()).unwrap().remaining.len(), 50);
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_switch_still_restores_and_stops_after_consecutive_timeouts() {
        let state = ModelDiscovery::default();
        let mut restores = 0;
        // Pass 1: a single timed-out model still restores and gets one follow-up chance
        // so a bad model at index 0 cannot hide valid models later in the catalog.
        let mut sweep = state.begin(catalog()).unwrap();
        let started = Instant::now();
        sweep
            .run(Some(AUTO_STEP), BATCH_SIZE, |model, restore| {
                if restore {
                    assert_eq!(model, "claude");
                    restores += 1;
                }
                async move {
                    sleep(if restore {
                        Duration::from_secs(1)
                    } else {
                        AUTO_TOTAL
                    })
                    .await;
                    Some(vec![])
                }
            })
            .await;
        assert_eq!(restores, 1);
        assert!(started.elapsed() > AUTO_STEP);
        assert!(sweep.learned.is_empty());
        assert!(sweep.follow_up);
        assert_eq!(sweep.remaining.len(), 49);
        *state.lock() = sweep;
        assert!(state.take_follow_up());

        // Pass 2: a second consecutive timeout-only pass restores and stops cleanly.
        let mut sweep = state.begin(catalog()).unwrap();
        sweep
            .run(Some(AUTO_STEP), BATCH_SIZE, |model, restore| {
                if restore {
                    assert_eq!(model, "claude");
                    restores += 1;
                }
                async move {
                    sleep(if restore {
                        Duration::from_secs(1)
                    } else {
                        AUTO_TOTAL
                    })
                    .await;
                    Some(vec![])
                }
            })
            .await;
        assert_eq!(restores, 2);
        assert!(sweep.learned.is_empty());
        assert!(!sweep.follow_up);
        assert_eq!(sweep.remaining.len(), 48);
    }

    #[tokio::test(start_paused = true)]
    async fn wholly_refused_batch_and_mid_batch_timeout_still_discover_later_models() {
        let state = ModelDiscovery::default();
        let mut passes = 0;
        loop {
            let mut sweep = state.begin(catalog()).unwrap();
            passes += 1;
            sweep
                .run(Some(AUTO_TOTAL), BATCH_SIZE, |model, restore| async move {
                    if restore {
                        assert_eq!(model, "claude");
                        return Some(vec![]);
                    }
                    // First entire batch (0..24) refuses selection; model-24 times out;
                    // model-25..49 succeed.
                    let idx: usize = model.strip_prefix("model-").unwrap().parse().unwrap();
                    if idx < BATCH_SIZE {
                        None
                    } else if idx == BATCH_SIZE {
                        sleep(AUTO_TOTAL).await;
                        Some(vec![])
                    } else {
                        Some(vec![])
                    }
                })
                .await;
            *state.lock() = sweep;
            assert!(passes <= 6);
            if !state.take_follow_up() {
                break;
            }
        }
        let sweep = state.begin(catalog()).unwrap();
        assert!(sweep.remaining.is_empty());
        assert!(sweep.completed.is_some());
        assert_eq!(sweep.learned.len(), 50 - BATCH_SIZE - 1);
        assert!(sweep.learned.contains_key("model-25"));
        assert!(sweep.learned.contains_key("model-49"));
    }

    #[tokio::test(start_paused = true)]
    async fn failed_restore_stops_follow_up_immediately() {
        let mut sweep = ModelDiscovery::default().begin(catalog()).unwrap();
        sweep
            .run(Some(AUTO_TOTAL), BATCH_SIZE, |model, restore| async move {
                if restore {
                    assert_eq!(model, "claude");
                    return None;
                }
                Some(vec![])
            })
            .await;
        assert!(!sweep.follow_up);
        assert!(sweep.completed.is_none());
    }

    #[test]
    fn changed_catalog_stops_continuation_and_rechecks_metadata() {
        let state = ModelDiscovery::default();
        let mut sweep = state.begin(catalog()).unwrap();
        sweep.learned.insert("model-1".into(), vec![]);
        sweep.follow_up = true;
        *state.lock() = sweep;
        assert!(state.take_follow_up());
        let mut changed = catalog();
        changed.models[1].reasoning_effort = Some(None);
        assert!(state.begin(changed).is_none());
        let mut changed = catalog();
        changed.models[1].reasoning_effort = Some(None);
        changed.models.reverse();
        let sweep = state.begin(changed).unwrap();
        assert!(sweep.learned.is_empty());
        assert_eq!(sweep.remaining[0], "model-49");
        assert!(!sweep.remaining.iter().any(|m| m == "model-1"));
    }
}
