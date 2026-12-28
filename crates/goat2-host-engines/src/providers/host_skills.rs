//! The host's skills in the provider rows, read again without checking any provider: a skill file
//! changed, and no provider process has to start to know that.

use super::{PROBE_DEADLINE, Providers, ProvidersHost};

impl Providers {
    /// Lists the host's skills again for every row that has them, the machine's and those of each
    /// folder a client looked at, and publishes the rows when one changed.
    pub async fn reload_host_skills(&self, host: &dyn ProvidersHost) {
        let _one = self.host_skills_reload.lock().await;
        // (instance, driver, folder); no folder for the machine's own list.
        let wanted: Vec<(String, String, Option<String>)> = {
            let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state
                .instances
                .iter()
                .filter(|i| state.host_skills.contains_key(&i.instance_id))
                .flat_map(|i| {
                    let folders = state.workspaces.get(&i.instance_id).into_iter().flatten();
                    std::iter::once(None)
                        .chain(folders.map(|w| Some(w.snapshot.cwd.clone())))
                        .map(|cwd| (i.instance_id.clone(), i.driver.clone(), cwd))
                })
                .collect()
        };
        for (id, driver, cwd) in wanted {
            let listing = host.host_skills(&driver, cwd.as_deref());
            let Ok(skills) = tokio::time::timeout(PROBE_DEADLINE, listing).await else {
                tracing::warn!(instance = %id, "host skills scan timed out after a skill changed");
                continue;
            };
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            // Only what is still listed: the instance or folder may have gone meanwhile.
            let held = match &cwd {
                None => state.host_skills.get_mut(&id),
                Some(cwd) => state
                    .workspaces
                    .get_mut(&id)
                    .and_then(|all| all.iter_mut().find(|w| w.snapshot.cwd == *cwd))
                    .map(|w| &mut w.host_skills),
            };
            if let Some(held) = held
                && *held != skills
            {
                *held = skills;
                self.publish_locked(host, &state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use goat2_contracts::ServerProviderSkill;
    use goat2_host_store::{LaneAStore, ThreadStore};

    use super::*;
    use crate::engine::fake::{FakeEngine, FakeScript};

    #[derive(Clone)]
    struct SkillHost {
        store: Arc<dyn ThreadStore>,
        providers: Arc<Providers>,
        description: Arc<Mutex<String>>,
    }

    #[async_trait::async_trait]
    impl ProvidersHost for SkillHost {
        fn track(&self, _task: &tokio::task::JoinHandle<()>) {}
        fn publish_refreshed(&self, _id: &goat2_contracts::ThreadId) -> bool {
            false
        }
        fn signin_links(&self) -> Vec<crate::SigninLink> {
            Vec::new()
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
        async fn host_skills(&self, _driver: &str, _cwd: Option<&str>) -> Vec<ServerProviderSkill> {
            vec![ServerProviderSkill {
                name: "deploy".into(),
                description: Some(self.description.lock().unwrap().clone()),
                path: "/skills/deploy".into(),
                scope: None,
                enabled: true,
                display_name: None,
                short_description: None,
                user_invocation_only: None,
                user_invocable: None,
                ..Default::default()
            }]
        }
        fn clone_host(&self) -> Arc<dyn ProvidersHost> {
            Arc::new(self.clone())
        }
    }

    fn shown(host: &SkillHost) -> Vec<String> {
        host.providers.with_current(|rows| {
            rows.into_iter()
                .flatten()
                .filter_map(|row| row.probe.skills.as_ref())
                .flatten()
                .filter(|skill| skill.name == "deploy")
                .filter_map(|skill| skill.description.clone())
                .collect()
        })
    }

    #[tokio::test]
    async fn an_edited_skill_reaches_the_rows_without_a_provider_check() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let factories = BTreeMap::from([("codex".to_owned(), Arc::new(fake.clone()) as _)]);
        let host = SkillHost {
            store: Arc::new(store),
            providers: Arc::new(Providers::open(dir.path(), factories)),
            description: Arc::new(Mutex::new("old".into())),
        };
        host.providers.refresh(&host, None).await.unwrap();
        assert_eq!(shown(&host), ["old"]);
        let probes = fake.probes();
        assert!(probes > 0);

        *host.description.lock().unwrap() = "edited".into();
        assert_eq!(shown(&host), ["old"]);
        host.providers.reload_host_skills(&host).await;
        assert_eq!(shown(&host), ["edited"]);
        assert_eq!(fake.probes(), probes, "no provider was started");

        // Nothing changed: nothing is sent.
        let mut list = host.providers.list.subscribe();
        list.mark_unchanged();
        host.providers.reload_host_skills(&host).await;
        assert!(!list.has_changed().unwrap());
    }
}
