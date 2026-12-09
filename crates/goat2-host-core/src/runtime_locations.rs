//! Keeps `<data dir>/runtime-locations` current while this host serves: its login-shell PATH
//! (goat2-host hydrates it at start, as provider launches use it) and the binaries its provider
//! probes resolved. The fleet updater's runtime probe reads it here and over SSH, so a runtime is
//! found and updated the way its provider runs it, never through a non-login SSH shell's PATH
//! ([crate::service::runtime_install]).

use goat2_contracts::ServerProviderEntry;

use crate::core::Host;
use crate::service::runtime_install::{RuntimeLocations, runtime_for_driver, write_record};

/// The record for the current provider list: per runtime the binary of its default instance
/// (instance id = driver), else of the first enabled instance that found one.
#[must_use]
pub fn record_from(login_path: String, providers: &[ServerProviderEntry]) -> RuntimeLocations {
    let mut entries: Vec<&ServerProviderEntry> = providers
        .iter()
        .filter(|e| e.enabled && e.probe.installed)
        .collect();
    entries.sort_by_key(|e| e.instance_id.as_str() != e.driver);
    let mut binaries: Vec<(String, String)> = Vec::new();
    for entry in entries {
        let (Some(runtime), Some(path)) = (
            runtime_for_driver(&entry.driver),
            entry.probe.binary_path.as_deref(),
        ) else {
            continue;
        };
        if path.starts_with('/') && !binaries.iter().any(|(r, _)| r == runtime) {
            binaries.push((runtime.to_owned(), path.to_owned()));
        }
    }
    RuntimeLocations {
        login_path,
        binaries,
    }
}

/// Writes the record now and again whenever the provider list changes.
pub fn start(host: &Host) {
    let data_dir = host.inner.opts.data_dir.clone();
    let mut list = host.inner.providers.subscribe();
    let task = tokio::spawn(async move {
        let mut last: Option<RuntimeLocations> = None;
        loop {
            let providers = list.borrow_and_update().clone().unwrap_or_default();
            let record = record_from(std::env::var("PATH").unwrap_or_default(), &providers);
            if last.as_ref() != Some(&record) {
                let dir = data_dir.clone();
                let next = record.clone();
                match tokio::task::spawn_blocking(move || write_record(&dir, &next)).await {
                    Ok(Ok(())) => last = Some(record),
                    Ok(Err(err)) => tracing::warn!(%err, "could not record runtime locations"),
                    Err(err) => tracing::warn!(%err, "runtime locations writer stopped"),
                }
            }
            if list.changed().await.is_err() {
                return;
            }
        }
    });
    host.track(&task);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(
        instance: &str,
        driver: &str,
        path: Option<&str>,
        enabled: bool,
    ) -> ServerProviderEntry {
        let mut value = serde_json::json!({
            "instanceId": instance, "driver": driver, "enabled": enabled,
            "capabilities": goat2_host_engines::engine::codex::codex_capabilities(),
            "probe": {"installed": true, "version": null, "status": "ready",
                "auth": {"status": "unknown"}, "models": [], "checkedAt": "2026-12-05T00:00:00Z"}
        });
        if let Some(path) = path {
            value["probe"]["binaryPath"] = serde_json::json!(path);
        }
        serde_json::from_value(value).expect("provider entry")
    }

    #[test]
    fn the_record_holds_each_runtimes_default_instance_binary() {
        let record = record_from(
            "/login/bin:/usr/bin".into(),
            &[
                entry("codex-work", "codex", Some("/work/bin/codex"), true),
                entry("codex", "codex", Some("/home/u/.local/bin/codex"), true),
                entry(
                    "antigravity",
                    "antigravity",
                    Some("/d/tools/antigravity-acp/x/agy_acp_server"),
                    true,
                ),
                entry("claudeAgent", "claudeAgent", Some("claude"), true),
                entry("pi", "pi", Some("/opt/pi"), false),
                entry("someAcp", "someAcp", Some("/opt/some-acp"), true),
            ],
        );
        assert_eq!(record.login_path, "/login/bin:/usr/bin");
        assert_eq!(
            record.binaries,
            vec![
                ("codex".to_owned(), "/home/u/.local/bin/codex".to_owned()),
                (
                    "agy".to_owned(),
                    "/d/tools/antigravity-acp/x/agy_acp_server".to_owned()
                ),
            ]
        );
    }
}
