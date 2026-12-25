//! Fleet updater apply workers operations.

use super::*;

impl FleetUpdater {
    pub(super) async fn ensure_snapshot_for_ids(
        &self,
        server_ids: &[String],
        runtime_ids: &[String],
        role: FleetRole,
    ) -> CachedFleetSnapshot {
        if let Some(cached) = self.read_cache() {
            let all_servers_known = server_ids
                .iter()
                .all(|id| resolve_server_entry(&cached, id).is_some());
            let all_runtimes_known = runtime_ids
                .iter()
                .all(|id| resolve_runtime_entry(&cached, id).is_some());
            // A remote server waits for this machine's server (the Hub), so its apply needs the
            // local server row: a check filtered to remote hosts left it out of the cache.
            let needs_local_hub = server_ids.iter().any(|id| {
                resolve_server_entry(&cached, id).is_some_and(|(entry, _)| !entry.is_local)
            });
            let has_local_hub = cached
                .check_result
                .app_and_servers
                .iter()
                .any(|s| s.is_local);
            if all_servers_known && all_runtimes_known && (!needs_local_hub || has_local_hub) {
                return cached;
            }
        }

        let _ = self.check_as(true, None, false, role).await;
        self.read_cache().unwrap_or_else(empty_snapshot)
    }

    pub(super) async fn run_server_applies(
        &self,
        items: Vec<(usize, FleetServerUpdateEntry, FleetTarget)>,
    ) -> Vec<(usize, FleetApplyItemResult)> {
        if items.is_empty() {
            return Vec::new();
        }
        let sem = Arc::new(Semaphore::new(self.config.effective_max_concurrency()));
        let mut join_set: JoinSet<(usize, FleetApplyItemResult)> = JoinSet::new();

        for (idx, entry, target) in items {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let apply_timeout = self.config.apply_timeout;
            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        idx,
                        failed_server_result(&entry, "fleet apply limiter closed".to_string()),
                    );
                };
                let result = match tokio::time::timeout(
                    apply_timeout,
                    backend.apply_server_update(&target, &entry),
                )
                .await
                {
                    Ok(Ok(outcome)) => server_outcome_to_result(&entry, outcome),
                    Ok(Err(err)) => failed_server_result(&entry, err),
                    Err(_) => failed_server_result(
                        &entry,
                        format!("server update timed out after {}s", apply_timeout.as_secs()),
                    ),
                };
                (idx, result)
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(item) => out.push(item),
                Err(join_err) => {
                    out.push((
                        usize::MAX,
                        FleetApplyItemResult {
                            id: "server-task".to_string(),
                            host: "fleet".to_string(),
                            target: "server".to_string(),
                            status: FleetApplyItemStatus::Failed,
                            from_version: None,
                            to_version: None,
                            open_codex_role: None,
                            error: Some(format!("server apply task aborted: {join_err}")),
                            waiting: None,
                        },
                    ));
                }
            }
        }
        out
    }

    pub(super) async fn run_runtime_applies_indexed(
        &self,
        items: Vec<(usize, FleetRuntimeUpdateEntry, FleetTarget)>,
    ) -> Vec<(usize, FleetApplyItemResult)> {
        if items.is_empty() {
            return Vec::new();
        }
        // An update here and one over ssh, which runs behind the Vault fence, refuse each other.
        let at_once = match goat2_engine_api::vault_fence::active() {
            Some(_) => 1,
            None => self.config.effective_max_concurrency(),
        };
        let sem = Arc::new(Semaphore::new(at_once));
        let mut join_set: JoinSet<(usize, FleetApplyItemResult)> = JoinSet::new();

        for (idx, entry, target) in items {
            let backend = Arc::clone(&self.backend);
            let sem = Arc::clone(&sem);
            let apply_timeout = self.config.apply_timeout;
            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (
                        idx,
                        failed_runtime_result(&entry, "fleet apply limiter closed".to_string()),
                    );
                };
                let result = execute_runtime_apply_with_timeout(
                    backend.as_ref(),
                    &target,
                    &entry,
                    apply_timeout,
                )
                .await;
                (idx, result)
            });
        }

        let mut out = Vec::new();
        while let Some(joined) = join_set.join_next().await {
            match joined {
                Ok(item) => out.push(item),
                Err(join_err) => {
                    out.push((
                        usize::MAX,
                        FleetApplyItemResult {
                            id: "runtime-task".to_string(),
                            host: "fleet".to_string(),
                            target: "runtime".to_string(),
                            status: FleetApplyItemStatus::Failed,
                            from_version: None,
                            to_version: None,
                            open_codex_role: None,
                            error: Some(format!("runtime apply task aborted: {join_err}")),
                            waiting: None,
                        },
                    ));
                }
            }
        }
        out
    }

    pub(super) async fn execute_single_runtime_apply(
        &self,
        target: &FleetTarget,
        entry: &FleetRuntimeUpdateEntry,
    ) -> FleetApplyItemResult {
        execute_runtime_apply_with_timeout(
            self.backend.as_ref(),
            target,
            entry,
            self.config.apply_timeout,
        )
        .await
    }
}
