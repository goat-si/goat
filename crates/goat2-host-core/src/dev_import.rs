//! Host-side Dev-to-Nightly/Release import binding (staging and validation live in
//! `goat2_host_ports::dev_import`, P16-1 C1.2).

pub use goat2_host_ports::dev_import::*;

use goat2_contracts::{HostSettings, Project};

use crate::core::Host;
use crate::providers::ProviderInstance;

impl DevImportTarget for Host {
    fn import_settings_if_absent(&self, sanitized: HostSettings) -> Result<bool, DevImportError> {
        let mem_cfg = (
            sanitized.memory_enabled,
            sanitized.memory_sync_enabled,
            sanitized.memory_episodic_retention,
            sanitized.memory_dream_enabled,
            sanitized.memory_dream_require_l1_approval,
            sanitized.memory_semantic_enabled,
            sanitized.memory_dream_model.clone(),
        );
        // P0-01.8: an import that turns memory off revokes the frozen session memory
        // durably first, as the settings change does; when that cannot be recorded nothing
        // is imported.
        if !mem_cfg.0
            && self.inner.secrets.memory().is_enabled()
            && let Err(why) = self.inner.secrets.memory().revoke_frozen_memory()
        {
            return Err(DevImportError::Internal(format!(
                "Could not turn memory off for the imported settings: {why}."
            )));
        }
        let wrote = self
            .inner
            .settings
            .import_if_absent(sanitized)
            .map_err(|_| DevImportError::Internal("Could not save imported settings.".into()))?;
        if wrote {
            self.inner.secrets.memory().update_settings_v2(
                mem_cfg.0, mem_cfg.1, mem_cfg.2, mem_cfg.3, mem_cfg.4, mem_cfg.5,
            );
            self.inner.secrets.memory().update_dream_model(mem_cfg.6);
            // P0-01.8: the policy moved; each live session that carries the withdrawn
            // memory drops the engine's own copy of it. Messages only: the engine calls run on
            // the actors' tasks, never under the memory send fence this import holds.
            if !mem_cfg.0 {
                self.withdraw_live_memory(None);
            }
        }
        Ok(wrote)
    }

    fn import_provider_instances_if_absent(
        &self,
        sanitized: Vec<ProviderInstance>,
    ) -> Result<Option<u32>, DevImportError> {
        self.inner
            .providers
            .import_if_absent(self, sanitized)
            .map_err(|refusal| match refusal {
                crate::providers::ProviderRefusal::NotAllowed(why) => {
                    DevImportError::Unavailable(why)
                }
                _ => DevImportError::Internal("Could not save imported provider instances.".into()),
            })
    }

    fn import_projects_if_absent(&self, rows: Vec<Project>) -> Result<bool, DevImportError> {
        let projects = self.inner.forge.projects().as_ref().map_err(|_| {
            DevImportError::Internal("Projects store is unavailable on this host.".into())
        })?;
        projects
            .import_if_absent(rows)
            .map_err(|_| DevImportError::Internal("Could not save imported projects.".into()))
    }
}

#[cfg(test)]
mod memory_turn_off_path_tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    fn rust_sources(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                rust_sources(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }

    /// The production part of a source file: up to its first inline top-level
    /// `#[cfg(test)] mod name {` (a `mod name;` declaration does not end it).
    fn production(source: &str) -> &str {
        let mut at = 0;
        let mut lines = source.split_inclusive('\n').peekable();
        while let Some(line) = lines.next() {
            if line.trim_end() == "#[cfg(test)]"
                && lines
                    .peek()
                    .is_some_and(|next| next.starts_with("mod ") && next.trim_end().ends_with('{'))
            {
                return &source[..at];
            }
            at += line.len();
        }
        source
    }

    /// P0-01.8 (light check R2 P1): the import holds the memory send fence until it has finished,
    /// also when the caller that awaits it is cancelled while it runs: no memory write is admitted
    /// in between.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_import_keeps_the_memory_send_fence_until_it_finishes() {
        use crate::core::{Host, HostOptions};
        use std::sync::Arc;
        use std::time::Duration;
        let root = tempfile::tempdir().unwrap();
        let dev_dir = root.path().join(".goat2-dev");
        let target = root.path().join(".goat2");
        std::fs::create_dir_all(&dev_dir).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(
            dev_dir.join("settings.json"),
            serde_json::to_vec(&goat2_contracts::HostSettingsFile {
                version: goat2_contracts::HOST_SETTINGS_FILE_VERSION,
                settings: goat2_contracts::HostSettings {
                    memory_enabled: false,
                    ..Default::default()
                },
            })
            .unwrap(),
        )
        .unwrap();
        let mut opts = HostOptions::new(target.clone(), 1, "t".into(), "/tmp".into());
        opts.dev_data_dir = Some(dev_dir);
        let (store, _) = crate::store::LaneAStore::open(&target).unwrap();
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
            crate::stall::StallRecorder::open(&target).unwrap(),
        )
        .unwrap();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        *super::DEV_IMPORT_TEST_PAUSE.lock().unwrap() = Some((entered_tx, release_rx));
        let caller = {
            let host = host.clone();
            tokio::spawn(async move { host.import_from_dev().await })
        };
        tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
            .await
            .unwrap()
            .expect("the import runs");
        // The caller goes away while the import runs.
        caller.abort();
        let _ = caller.await;
        assert!(
            tokio::time::timeout(
                Duration::from_millis(300),
                host.inner.secrets.memory().send_fence_read()
            )
            .await
            .is_err(),
            "a memory write was admitted while the cancelled import still runs"
        );
        release_tx.send(()).unwrap();
        tokio::time::timeout(
            Duration::from_secs(10),
            host.inner.secrets.memory().send_fence_read(),
        )
        .await
        .expect("admitted once the import finished");
        assert!(
            !host.inner.secrets.memory().is_enabled(),
            "the import finished"
        );
        host.shutdown().await;
    }

    /// P0-01.8 (coordinator P2): every production path that sets the memory service's settings
    /// is listed here. One that can turn memory off revokes the frozen session memory durably
    /// first (`revoke_frozen_memory`) and refuses the change when that cannot be recorded; the
    /// startup call applies the settings the service was opened with, so it turns nothing off. A
    /// new caller fails this test until it is added here, with its revocation.
    #[test]
    fn every_memory_turn_off_path_revokes_first() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("crates dir");
        let mut sources = Vec::new();
        for krate in std::fs::read_dir(crates).expect("crates").flatten() {
            rust_sources(&krate.path().join("src"), &mut sources);
        }
        let mut callers: BTreeMap<String, usize> = BTreeMap::new();
        let mut revoking: Vec<String> = Vec::new();
        for path in sources {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name == "tests.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let Ok(source) = std::fs::read_to_string(&path) else {
                continue;
            };
            let code: String = production(&source)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let calls = code.matches("memory.update_settings(").count()
                + code.matches("memory.update_settings_v2(").count()
                + code.matches("memory().update_settings(").count()
                + code.matches("memory().update_settings_v2(").count();
            if calls == 0 {
                continue;
            }
            let rel = path
                .strip_prefix(crates)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if code.contains(".revoke_frozen_memory()") || code.contains(".settings_change_fence(")
            {
                revoking.push(rel.clone());
            }
            callers.insert(rel, calls);
        }
        let policy_src =
            std::fs::read_to_string(crates.join("goat2-host-memory/src/memory/service/policy.rs"))
                .expect("memory policy service file");
        let policy_code: String = production(&policy_src)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(
            policy_code.contains("fnsettings_change_fence(")
                && policy_code.contains(".revoke_frozen_memory()"),
            "settings_change_fence must revoke frozen session memory before turning memory off"
        );
        assert_eq!(
            callers,
            BTreeMap::from([
                // Settings change (execute_9): revokes under the memory send fence, or refuses.
                (
                    "goat2-host-core/src/core/commands/execute_8_9_14.rs".to_owned(),
                    1
                ),
                // Host startup: the settings the service was opened with (no turn-off).
                ("goat2-host-core/src/core/host_open.rs".to_owned(), 1),
                // Dev import: revokes before it writes, or refuses the import.
                ("goat2-host-core/src/dev_import.rs".to_owned(), 1),
            ]),
            "a production path sets the memory settings: list it, and revoke first if it can turn memory off"
        );
        for path in [
            "goat2-host-core/src/core/commands/execute_8_9_14.rs",
            "goat2-host-core/src/dev_import.rs",
        ] {
            assert!(
                revoking.iter().any(|p| p == path),
                "{path} can turn memory off but does not revoke the frozen session memory first"
            );
        }
    }
}
