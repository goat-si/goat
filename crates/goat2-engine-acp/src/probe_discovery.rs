//! Read model-specific options in the disposable registry probe session.
//! See v1 modelDiscovery.ts:33-91 and learnedModelOptions.ts:205-246.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use goat2_contracts::ProviderOptionDescriptor;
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
const AUTO_TOTAL: Duration = Duration::from_secs(10);
const AUTO_STEP: Duration = Duration::from_secs(3);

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
}

/// One provider binding's in-memory options. The host serializes probes, so a pass
/// owns the sweep while awaiting the agent and never holds a lock across an RPC.
#[derive(Debug, Default)]
pub struct ModelDiscovery(Mutex<Sweep>);

impl ModelDiscovery {
    fn lock(&self) -> MutexGuard<'_, Sweep> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(super) fn clear(&self) {
        *self.lock() = Sweep::default();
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
        let mut progressed = false;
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
                    progressed = true;
                }
                Ok(None) => {} // A refused or unconfirmed switch has no options.
                Err(_) => {
                    progressed = false;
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
        if progressed && matches!(restored, Ok(Some(_))) {
            if self.remaining.is_empty() {
                self.completed = Some(Instant::now());
            } else {
                self.follow_up = true;
            }
        }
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
    sweep
        .run(None, usize::MAX, |model, restore| {
            select_model(session, id, model, restore)
        })
        .await;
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
    let budget = deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(RESTORE_TIMEOUT + super::super::PROBE_SESSION_DELETE_TIMEOUT)
        .min(AUTO_TOTAL);
    // Standalone probes have no host to resume them, so use their entire time budget.
    let limit = if config.model_discovery.is_some() {
        BATCH_SIZE
    } else {
        usize::MAX
    };
    sweep
        .run(Some(budget), limit, |model, restore| {
            select_model(session, id, model, restore)
        })
        .await;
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
                    description: None,
                    reasoning_effort: None,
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
    async fn timed_out_switch_still_restores_and_stops() {
        let mut sweep = ModelDiscovery::default().begin(catalog()).unwrap();
        let started = Instant::now();
        let mut restored = false;
        sweep
            .run(Some(AUTO_STEP), BATCH_SIZE, |model, restore| {
                if restore {
                    assert_eq!(model, "claude");
                    restored = true;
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
        assert!(restored && started.elapsed() > AUTO_STEP);
        assert!(sweep.learned.is_empty());
        assert!(!sweep.follow_up);
        assert_eq!(sweep.remaining.len(), 49);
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
