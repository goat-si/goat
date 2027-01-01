//! Host-side Codex hook listing and atomic trust/enablement service.
//!
//! Lives inside [`Providers`] (zero new fields on `goat2-host-core::Inner`) and enforces:
//! - 30 s TTL cache keyed by `(resolved_config_home, canonical_cwd, cache_generation)`,
//! - single-flight deduplication for concurrent reads of the same key,
//! - bounded read concurrency (max 2 concurrent `codex app-server` probes),
//! - per-config-home write serialization, and
//! - multi-instance `restart_stale_sessions` across every Codex instance sharing the same
//!   resolved `config.toml` home on `CodexHooksStatus::Ok` (never on `Overridden` or `Conflict`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::{CodexHooksRequest, CodexHooksResult, CodexHooksStatus};
use goat2_engine_api::macos_asks::MACOS_ASKS;
use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget};
use tokio::sync::{Semaphore, watch};

use super::{ProviderInstance, ProviderRefusal, Providers};
use crate::ProvidersHost;

const CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_CACHE_ENTRIES: usize = 64;
const MAX_CONCURRENT_LIST_PROBES: usize = 2;
const CODEX_DRIVER: &str = "codex";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    config_home: PathBuf,
    instance_id: String,
    cwd: String,
    generation: u64,
}

/// Removes an in-flight single-flight entry even if the leader future is dropped or cancelled.
struct InFlightGuard<'a> {
    state: &'a CodexHooksState,
    key: CacheKey,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.state
            .in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

#[derive(Clone)]
struct CachedHooks {
    fetched_at: Instant,
    result: CodexHooksResult,
}

type InFlightResult = Option<Result<CodexHooksResult, ProviderRefusal>>;

/// Shared cache, single-flight table, read semaphore, and per-home write locks for Codex hooks.
pub(crate) struct CodexHooksState {
    cache: Mutex<HashMap<CacheKey, CachedHooks>>,
    generations: Mutex<HashMap<PathBuf, u64>>,
    in_flight: Mutex<HashMap<CacheKey, watch::Receiver<InFlightResult>>>,
    read_slots: Arc<Semaphore>,
    write_locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
}

impl Default for CodexHooksState {
    fn default() -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            generations: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            read_slots: Arc::new(Semaphore::new(MAX_CONCURRENT_LIST_PROBES)),
            write_locks: Mutex::new(HashMap::new()),
        }
    }
}

impl CodexHooksState {
    fn generation(&self, config_home: &Path) -> u64 {
        self.generations
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(config_home)
            .copied()
            .unwrap_or(0)
    }

    fn invalidate(&self, config_home: &Path) -> u64 {
        let next = {
            let mut gens = self.generations.lock().unwrap_or_else(|p| p.into_inner());
            let entry = gens.entry(config_home.to_path_buf()).or_insert(0);
            *entry = entry.saturating_add(1);
            *entry
        };
        self.cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|k, _| k.config_home != config_home);
        next
    }

    fn write_lock(&self, config_home: &Path) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.write_locks.lock().unwrap_or_else(|p| p.into_inner());
        Arc::clone(
            locks
                .entry(config_home.to_path_buf())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    fn get_cached(&self, key: &CacheKey) -> Option<CodexHooksResult> {
        let now = Instant::now();
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        match cache.get(key) {
            Some(entry) if now.duration_since(entry.fetched_at) <= CACHE_TTL => {
                Some(entry.result.clone())
            }
            Some(_) => {
                cache.remove(key);
                None
            }
            None => None,
        }
    }

    fn put_cached(&self, key: CacheKey, result: CodexHooksResult) {
        let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
        if cache.len() >= MAX_CACHE_ENTRIES && !cache.contains_key(&key) {
            let now = Instant::now();
            cache.retain(|_, v| now.duration_since(v.fetched_at) <= CACHE_TTL);
            if cache.len() >= MAX_CACHE_ENTRIES
                && let Some(oldest) = cache
                    .iter()
                    .min_by_key(|(_, v)| v.fetched_at)
                    .map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
            }
        }
        cache.insert(
            key,
            CachedHooks {
                fetched_at: Instant::now(),
                result,
            },
        );
    }
}

fn canonical_cwd_key(cwd: Option<&str>) -> String {
    let Some(raw) = cwd.map(str::trim).filter(|s| !s.is_empty()) else {
        return String::new();
    };
    std::fs::canonicalize(raw)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| raw.to_owned())
}

fn map_engine_error(err: EngineError) -> ProviderRefusal {
    match err {
        EngineError::Unsupported(msg) => ProviderRefusal::NotAvailable(msg),
        EngineError::NotAllowed(msg) => ProviderRefusal::Invalid(msg),
        EngineError::Unavailable(msg)
        | EngineError::StartFailed(msg)
        | EngineError::Transport(msg) => ProviderRefusal::DriverUnavailable(msg),
        EngineError::Refused { message, .. } => ProviderRefusal::Invalid(message),
        other => ProviderRefusal::DriverUnavailable(other.to_string()),
    }
}

struct ResolvedScope {
    instance: ProviderInstance,
    target: ProviderTarget,
    factory: Arc<dyn EngineFactory>,
    config_home: PathBuf,
    cwds: Vec<String>,
    cwd_key: String,
}

impl Providers {
    fn resolve_codex_hooks_scope(
        &self,
        host: &dyn ProvidersHost,
        instance_id: Option<&str>,
        cwd: Option<&str>,
        thread_id: Option<&goat2_contracts::ThreadId>,
        resolved_thread_cwd: Option<String>,
    ) -> Result<ResolvedScope, ProviderRefusal> {
        let (target_instance_id, effective_cwd) = if let Some(tid) = thread_id {
            let Some(card) = host.store().card(tid) else {
                return Err(ProviderRefusal::Invalid("Thread not found.".into()));
            };
            if card.machine.is_some() {
                return Err(ProviderRefusal::Invalid(
                    "Thread does not belong to this machine.".into(),
                ));
            }
            let card_inst = card.engine.provider_instance_id.as_str().to_owned();
            if let Some(requested) = instance_id
                && requested != card_inst
            {
                return Err(ProviderRefusal::Invalid(
                    "instanceId does not match the thread's provider instance.".into(),
                ));
            }
            (card_inst, resolved_thread_cwd)
        } else {
            (
                instance_id.unwrap_or(CODEX_DRIVER).to_owned(),
                cwd.map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )
        };

        let Some(instance) = self.instance(&target_instance_id) else {
            return Err(ProviderRefusal::Invalid(format!(
                "Unknown provider instance '{target_instance_id}'."
            )));
        };
        if instance.driver != CODEX_DRIVER {
            return Err(ProviderRefusal::NotAvailable(
                "Codex hooks are only supported for Codex provider instances.".into(),
            ));
        }
        let Some(factory) = self.factory_of(&instance) else {
            return Err(ProviderRefusal::DriverUnavailable(
                "Codex driver is not available on this host.".into(),
            ));
        };
        let target = self
            .target_of(&instance)
            .map_err(ProviderRefusal::Invalid)?;
        let config_home = factory
            .codex_config_home(&target)
            .unwrap_or_else(|| PathBuf::from(&instance.instance_id));
        let cwd_key = canonical_cwd_key(effective_cwd.as_deref());
        let cwds = effective_cwd.into_iter().collect();
        Ok(ResolvedScope {
            instance,
            target,
            factory,
            config_home,
            cwds,
            cwd_key,
        })
    }

    fn codex_instances_sharing_config_home(&self, config_home: &Path) -> Vec<String> {
        let instances: Vec<ProviderInstance> = {
            let state = self.state.lock().expect("providers");
            state
                .instances
                .iter()
                .filter(|i| i.driver == CODEX_DRIVER)
                .cloned()
                .collect()
        };
        let mut matching = Vec::new();
        for inst in instances {
            let Some(factory) = self.factory_of(&inst) else {
                continue;
            };
            let Ok(target) = self.target_of(&inst) else {
                continue;
            };
            if factory.codex_config_home(&target).as_deref() == Some(config_home) {
                matching.push(inst.instance_id);
            }
        }
        matching
    }

    /// Executes a `codex_hooks` (`list` or `update`) request against the owning Codex instance.
    pub async fn handle_codex_hooks(
        &self,
        host: &dyn ProvidersHost,
        request: CodexHooksRequest,
        resolved_thread_cwd: Option<String>,
    ) -> Result<CodexHooksResult, ProviderRefusal> {
        match request {
            CodexHooksRequest::List {
                instance_id,
                cwd,
                thread_id,
                force_refresh,
            } => {
                let scope = self.resolve_codex_hooks_scope(
                    host,
                    instance_id.as_ref().map(|id| id.as_str()),
                    cwd.as_deref(),
                    thread_id.as_ref(),
                    resolved_thread_cwd,
                )?;
                let force = force_refresh.unwrap_or(false);
                let cache_key = CacheKey {
                    config_home: scope.config_home.clone(),
                    instance_id: scope.instance.instance_id.clone(),
                    cwd: scope.cwd_key.clone(),
                    generation: self.codex_hooks.generation(&scope.config_home),
                };
                if !force && let Some(hit) = self.codex_hooks.get_cached(&cache_key) {
                    return Ok(hit);
                }

                // Single-flight deduplication when not forcing a fresh probe.
                let mut leader_tx: Option<watch::Sender<InFlightResult>> = None;
                let mut _in_flight_guard: Option<InFlightGuard<'_>> = None;
                if !force {
                    let existing_rx = {
                        let mut in_flight = self
                            .codex_hooks
                            .in_flight
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        if let Some(rx) = in_flight.get(&cache_key).cloned() {
                            Some(rx)
                        } else {
                            let (tx, rx) = watch::channel(None);
                            in_flight.insert(cache_key.clone(), rx);
                            leader_tx = Some(tx);
                            None
                        }
                    };
                    if leader_tx.is_some() {
                        _in_flight_guard = Some(InFlightGuard {
                            state: &self.codex_hooks,
                            key: cache_key.clone(),
                        });
                    }
                    if let Some(mut rx) = existing_rx {
                        while rx.borrow().is_none() {
                            if rx.changed().await.is_err() {
                                break;
                            }
                        }
                        if let Some(res) = rx.borrow().clone() {
                            return res;
                        }
                    }
                }

                let permit = self
                    .codex_hooks
                    .read_slots
                    .clone()
                    .acquire_owned()
                    .await
                    .map_err(|_| {
                        ProviderRefusal::DriverUnavailable("Codex hooks probe unavailable.".into())
                    })?;
                // The window asks by itself when it shows a thread.
                let res = match super::refresh::held_program(&*scope.factory, &scope.target).await {
                    Some(_) => Err(ProviderRefusal::DriverUnavailable(MACOS_ASKS.to_owned())),
                    None => (scope.factory)
                        .list_codex_hooks(&scope.target, &scope.cwds)
                        .await
                        .map_err(map_engine_error),
                };
                drop(permit);

                if let Ok(ref ok) = res {
                    let current_gen = self.codex_hooks.generation(&scope.config_home);
                    if current_gen == cache_key.generation {
                        self.codex_hooks.put_cached(cache_key.clone(), ok.clone());
                    }
                }
                if let Some(tx) = leader_tx {
                    let _ = tx.send(Some(res.clone()));
                }
                drop(_in_flight_guard);
                res
            }
            CodexHooksRequest::Update {
                instance_id,
                cwd,
                thread_id,
                updates,
            } => {
                super::fence_change::check_hooks_change()?;
                let scope = self.resolve_codex_hooks_scope(
                    host,
                    instance_id.as_ref().map(|id| id.as_str()),
                    cwd.as_deref(),
                    thread_id.as_ref(),
                    resolved_thread_cwd,
                )?;
                let write_lock = self.codex_hooks.write_lock(&scope.config_home);
                let _guard = write_lock.lock().await;
                let res = scope
                    .factory
                    .update_codex_hooks(&scope.target, &scope.cwds, &updates)
                    .await
                    .map_err(map_engine_error)?;

                match res.status {
                    CodexHooksStatus::Ok => {
                        let next_gen = self.codex_hooks.invalidate(&scope.config_home);
                        self.codex_hooks.put_cached(
                            CacheKey {
                                config_home: scope.config_home.clone(),
                                instance_id: scope.instance.instance_id.clone(),
                                cwd: scope.cwd_key.clone(),
                                generation: next_gen,
                            },
                            res.clone(),
                        );
                        // Release the per-home write lock before recycling idle sessions so a
                        // subsequent write never blocks on session shutdowns.
                        drop(_guard);
                        // Recycle idle sessions across EVERY Codex instance sharing this config.toml!
                        let mut affected =
                            self.codex_instances_sharing_config_home(&scope.config_home);
                        if !affected.contains(&scope.instance.instance_id) {
                            affected.push(scope.instance.instance_id.clone());
                        }
                        for inst_id in affected {
                            let _ = host.restart_stale_sessions(&inst_id).await;
                        }
                    }
                    CodexHooksStatus::Conflict => {
                        self.codex_hooks.invalidate(&scope.config_home);
                    }
                    CodexHooksStatus::Overridden | CodexHooksStatus::Unsupported => {}
                }
                Ok(res)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use goat2_contracts::{
        CodexHookHandler, CodexHookMetadata, CodexHookSource, CodexHookStateUpdate,
        CodexHookTrustStatus, CodexHooksListEntry, ProviderCapabilities, ThreadId,
    };
    use goat2_engine_api::{EngineHandle, SessionSpec};
    use goat2_host_store::{LaneAStore, ThreadStore};
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct MockCodexFactory {
        shared_home: PathBuf,
        list_calls: Arc<AtomicUsize>,
        status_to_return: Mutex<CodexHooksStatus>,
    }

    #[async_trait]
    impl EngineFactory for MockCodexFactory {
        async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
            Err(EngineError::Unsupported("mock".into()))
        }
        fn capabilities(&self) -> ProviderCapabilities {
            crate::engine::codex::codex_capabilities()
        }
        fn codex_config_home(&self, _target: &ProviderTarget) -> Option<PathBuf> {
            Some(self.shared_home.clone())
        }
        async fn list_codex_hooks(
            &self,
            _target: &ProviderTarget,
            cwds: &[String],
        ) -> Result<CodexHooksResult, EngineError> {
            self.list_calls.fetch_add(1, Ordering::SeqCst);
            Ok(CodexHooksResult {
                status: CodexHooksStatus::Ok,
                bypass_hook_trust: false,
                entries: vec![CodexHooksListEntry {
                    cwd: cwds.first().cloned().unwrap_or_default(),
                    hooks: vec![CodexHookMetadata {
                        hook_id: "codex_hook_0123456789abcdef0123456789abcdef".into(),
                        event_name: "preToolUse".into(),
                        handler: CodexHookHandler::Command {
                            command: "echo hi".into(),
                            r#async: false,
                        },
                        matcher: Some("Bash".into()),
                        timeout_sec: 30,
                        status_message: None,
                        additional_context_limit: None,
                        source_path: "/repo/.codex/hooks.json".into(),
                        source: CodexHookSource::Project,
                        plugin_id: None,
                        environment_id: None,
                        display_order: 0,
                        enabled: true,
                        is_managed: false,
                        current_hash: "decl/content".into(),
                        trust_status: CodexHookTrustStatus::Untrusted,
                    }],
                    warnings: vec![],
                    errors: vec![],
                }],
                message: None,
            })
        }
        async fn update_codex_hooks(
            &self,
            _target: &ProviderTarget,
            cwds: &[String],
            _updates: &[CodexHookStateUpdate],
        ) -> Result<CodexHooksResult, EngineError> {
            let status = *self.status_to_return.lock().unwrap();
            Ok(CodexHooksResult {
                status,
                bypass_hook_trust: false,
                entries: vec![CodexHooksListEntry {
                    cwd: cwds.first().cloned().unwrap_or_default(),
                    hooks: vec![],
                    warnings: vec![],
                    errors: vec![],
                }],
                message: None,
            })
        }
    }

    struct MockProvidersHost {
        store: Arc<dyn ThreadStore>,
        providers: Arc<Providers>,
        restarted: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl ProvidersHost for MockProvidersHost {
        fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
        fn publish_refreshed(&self, _id: &ThreadId) -> bool {
            false
        }
        fn signin_links(&self) -> Vec<crate::SigninLink> {
            vec![]
        }
        fn store(&self) -> &Arc<dyn ThreadStore> {
            &self.store
        }
        fn providers(&self) -> &Providers {
            &self.providers
        }
        fn sandbox_gate_reason(&self) -> Option<String> {
            None
        }
        fn plan_mode_enabled(&self) -> bool {
            false
        }
        async fn host_skills(
            &self,
            _driver: &str,
            _cwd: Option<&str>,
        ) -> Vec<goat2_contracts::ServerProviderSkill> {
            vec![]
        }
        async fn restart_stale_sessions(&self, instance_id: &str) -> usize {
            self.restarted.lock().unwrap().push(instance_id.to_owned());
            1
        }
        fn clone_host(&self) -> Arc<dyn ProvidersHost> {
            Arc::new(Self {
                store: Arc::clone(&self.store),
                providers: Arc::clone(&self.providers),
                restarted: Arc::clone(&self.restarted),
            })
        }
    }

    #[tokio::test]
    async fn cache_dedupes_reads_and_ok_update_restarts_all_shared_home_instances_not_overridden() {
        let dir = tempfile::tempdir().unwrap();
        let shared_home = dir.path().join("shared-codex");
        let list_calls = Arc::new(AtomicUsize::new(0));
        let factory = Arc::new(MockCodexFactory {
            shared_home: shared_home.clone(),
            list_calls: Arc::clone(&list_calls),
            status_to_return: Mutex::new(CodexHooksStatus::Overridden),
        });
        let mut factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::new();
        factories.insert("codex".into(), factory.clone());
        let providers = Arc::new(Providers::open(dir.path(), factories));
        // Add a second Codex overlay instance sharing the same config home.
        providers
            .state
            .lock()
            .unwrap()
            .instances
            .push(ProviderInstance {
                instance_id: "codex-work".into(),
                driver: "codex".into(),
                enabled: true,
                ..Default::default()
            });
        let restarted = Arc::new(Mutex::new(Vec::new()));
        let (store, _) = LaneAStore::open(&dir.path().join("store")).unwrap();
        let host = MockProvidersHost {
            store: Arc::new(store),
            providers: Arc::clone(&providers),
            restarted: Arc::clone(&restarted),
        };

        // 1. Two cached reads only invoke the engine once.
        let req = CodexHooksRequest::List {
            instance_id: None,
            cwd: Some("/repo".into()),
            thread_id: None,
            force_refresh: None,
        };
        let _ = providers
            .handle_codex_hooks(&host, req.clone(), None)
            .await
            .unwrap();
        let _ = providers
            .handle_codex_hooks(&host, req.clone(), None)
            .await
            .unwrap();
        assert_eq!(list_calls.load(Ordering::SeqCst), 1);

        // 2. Overridden write does NOT recycle sessions.
        let update_req = CodexHooksRequest::Update {
            instance_id: None,
            cwd: Some("/repo".into()),
            thread_id: None,
            updates: vec![CodexHookStateUpdate {
                hook_id: "codex_hook_0123456789abcdef0123456789abcdef".into(),
                trusted_hash: Some("decl/content".into()),
                enabled: None,
            }],
        };
        let overridden = providers
            .handle_codex_hooks(&host, update_req.clone(), None)
            .await
            .unwrap();
        assert_eq!(overridden.status, CodexHooksStatus::Overridden);
        assert!(restarted.lock().unwrap().is_empty());

        // 3. Ok write recycles BOTH `codex` and `codex-work` sharing the resolved config home!
        *factory.status_to_return.lock().unwrap() = CodexHooksStatus::Ok;
        let ok = providers
            .handle_codex_hooks(&host, update_req, None)
            .await
            .unwrap();
        assert_eq!(ok.status, CodexHooksStatus::Ok);
        let mut got = restarted.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["codex".to_owned(), "codex-work".to_owned()]);
    }
}
