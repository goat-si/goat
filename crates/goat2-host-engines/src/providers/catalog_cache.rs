//! Durable per-instance model catalog cache on disk (`<dataDir>/provider-catalog-cache.json`).
//!
//! Keeps last-known discovered models across host restarts, cold starts, and signed-out or
//! disabled states so pickers and MCP queries can list supported models annotated with live
//! login status instead of blank `[]` lists. Never stores secrets, emails, or raw user paths.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use goat2_contracts::{ProviderProbeResult, ServerProviderModel};
use goat2_host_kit::durable_fs::write_json_atomic_private;
use goat2_host_kit::primitives::{hex_encode, now_ms};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const CACHE_FILE: &str = "provider-catalog-cache.json";
const CACHE_VERSION: u32 = 1;
/// Short provisional TTL when a probe returned at most one model (e.g. cold or synthetic default).
pub const PROVISIONAL_TTL_MS: u64 = 30_000;
/// Steady-state TTL for a populated discovered catalog.
pub const STEADY_TTL_MS: u64 = 15 * 60 * 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CachedProviderCatalog {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binary_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_digest: Option<String>,
    pub fetched_at: String,
    pub fetched_at_ms: u64,
    pub models: Vec<ServerProviderModel>,
}

impl CachedProviderCatalog {
    /// Provisional 30s TTL when at most one model was cached; 15m steady TTL otherwise.
    pub fn ttl_ms(&self) -> u64 {
        if self.models.len() <= 1 {
            PROVISIONAL_TTL_MS
        } else {
            STEADY_TTL_MS
        }
    }

    /// Whether the cached entry is still within its freshness window at `now_ms`.
    pub fn is_fresh(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.fetched_at_ms) < self.ttl_ms()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DiskCatalogCache {
    version: u32,
    entries: BTreeMap<String, CachedProviderCatalog>,
}

/// In-memory view backed by `<dataDir>/provider-catalog-cache.json`.
#[derive(Debug, Clone)]
pub struct ProviderCatalogCache {
    path: PathBuf,
    entries: BTreeMap<String, CachedProviderCatalog>,
}

/// Maximum size read from `<dataDir>/provider-catalog-cache.json` (8 MiB).
const MAX_CACHE_FILE_BYTES: u64 = 8 * 1024 * 1024;

impl ProviderCatalogCache {
    /// Load from `<dataDir>/provider-catalog-cache.json`, ignoring missing, oversized, or corrupt files.
    pub fn open(data_dir: &Path) -> Self {
        let path = data_dir.join(CACHE_FILE);
        let mut entries = std::fs::metadata(&path)
            .ok()
            .filter(|meta| meta.len() <= MAX_CACHE_FILE_BYTES)
            .and_then(|_| std::fs::read(&path).ok())
            .and_then(|bytes| serde_json::from_slice::<DiskCatalogCache>(&bytes).ok())
            .filter(|disk| disk.version == CACHE_VERSION)
            .map(|disk| disk.entries)
            .unwrap_or_default();
        for cached in entries.values_mut() {
            for model in &mut cached.models {
                goat2_engine_api::service_tier_policy::filter_provider_model_auto(model, false);
            }
        }
        Self { path, entries }
    }

    pub fn get(&self, instance_id: &str) -> Option<&CachedProviderCatalog> {
        self.entries.get(instance_id)
    }

    /// Record a live probe's non-empty model list and return a snapshot to persist outside locks.
    pub fn record_probe(
        &mut self,
        instance_id: &str,
        probe: &ProviderProbeResult,
        now_ms: u64,
    ) -> Option<DiskCatalogPayload> {
        if probe.models.is_empty() {
            return None;
        }
        let mut models = probe.models.clone();
        for model in &mut models {
            goat2_engine_api::service_tier_policy::filter_provider_model_auto(model, false);
        }
        let next = CachedProviderCatalog {
            binary_fingerprint: binary_fingerprint(probe),
            account_digest: account_digest(probe),
            fetched_at: probe.checked_at.clone(),
            fetched_at_ms: now_ms,
            models,
        };
        if self.entries.get(instance_id) == Some(&next) {
            return None;
        }
        self.entries.insert(instance_id.to_owned(), next);
        Some(self.payload())
    }

    /// Remove one instance's cached catalog (e.g. on instance deletion).
    pub fn remove(&mut self, instance_id: &str) -> Option<DiskCatalogPayload> {
        self.entries.remove(instance_id)?;
        Some(self.payload())
    }

    /// Snapshot the current cache state for serialized disk persistence.
    pub fn snapshot(&self) -> DiskCatalogPayload {
        self.payload()
    }

    fn payload(&self) -> DiskCatalogPayload {
        DiskCatalogPayload {
            path: self.path.clone(),
            disk: DiskCatalogCache {
                version: CACHE_VERSION,
                entries: self.entries.clone(),
            },
        }
    }
}

/// Owned snapshot written atomically to disk without holding the provider state lock.
#[derive(Debug, Clone)]
pub struct DiskCatalogPayload {
    path: PathBuf,
    disk: DiskCatalogCache,
}

impl DiskCatalogPayload {
    pub fn write(&self) -> std::io::Result<()> {
        write_json_atomic_private(&self.path, &self.disk, true)
    }
}

/// Non-secret SHA-256 fingerprint of a probed binary identity (version + canonical path metadata).
pub fn binary_fingerprint_for_path(
    version: Option<&str>,
    binary_path: Option<&str>,
) -> Option<String> {
    let mut hasher = Sha256::new();
    let mut any = false;
    if let Some(version) = version.filter(|v| !v.trim().is_empty()) {
        hasher.update(b"ver:");
        hasher.update(version.trim().as_bytes());
        any = true;
    }
    if let Some(bin) = binary_path.filter(|p| !p.trim().is_empty()) {
        let canonical = std::fs::canonicalize(bin).unwrap_or_else(|_| PathBuf::from(bin));
        hasher.update(b"|bin:");
        hasher.update(canonical.to_string_lossy().as_bytes());
        if let Ok(meta) = std::fs::metadata(&canonical) {
            hasher.update(b"|len:");
            hasher.update(meta.len().to_le_bytes());
            if let Ok(modified) = meta.modified()
                && let Ok(dur) = modified.duration_since(std::time::UNIX_EPOCH)
            {
                hasher.update(b"|mtime:");
                hasher.update(dur.as_secs().to_le_bytes());
            }
        }
        any = true;
    }
    any.then(|| hex_encode(&hasher.finalize()))
}

/// Non-secret SHA-256 fingerprint of the probed binary identity (version + canonical path metadata).
pub fn binary_fingerprint(probe: &ProviderProbeResult) -> Option<String> {
    binary_fingerprint_for_path(probe.version.as_deref(), probe.binary_path.as_deref())
}

/// Non-secret SHA-256 digest of account scope (never persists raw email/profile/workspace strings).
pub fn account_digest(probe: &ProviderProbeResult) -> Option<String> {
    let auth = &probe.auth;
    let fields = [
        auth.auth_type.as_deref(),
        auth.email.as_deref(),
        auth.profile_id.as_deref(),
        auth.workspace_id.as_deref(),
        auth.endpoint.as_deref(),
    ];
    if fields.iter().all(|f| f.is_none_or(|s| s.trim().is_empty())) {
        return None;
    }
    let mut hasher = Sha256::new();
    for field in fields {
        hasher.update(field.unwrap_or_default().trim().as_bytes());
        hasher.update([0]);
    }
    Some(hex_encode(&hasher.finalize()))
}

pub fn now_unix_ms() -> u64 {
    now_ms()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
    };

    fn sample_probe(models: Vec<&str>) -> ProviderProbeResult {
        ProviderProbeResult {
            installed: true,
            version: Some("1.2.3".into()),
            installed_version: None,
            cli: None,
            binary_path: None,
            status: ServerProviderState::Ready,
            auth: ServerProviderAuth {
                email: Some("person@example.com".into()),
                ..ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated)
            },
            provider_sources: None,
            models: models
                .into_iter()
                .map(|slug| ServerProviderModel {
                    slug: slug.into(),
                    name: slug.into(),
                    short_name: None,
                    sub_provider: None,
                    aliases: None,
                    badge: None,
                    is_custom: false,
                    is_default: None,
                    is_legacy: None,
                    supports_text_generation: None,
                    capabilities: None,
                })
                .collect(),
            slash_commands: None,
            skills: None,
            checked_at: "2026-12-11T00:00:00Z".into(),
            message: None,
            catalog_freshness: None,
            catalog_fetched_at: None,
        }
    }

    #[test]
    fn disk_cache_roundtrips_without_persisting_raw_email_and_applies_ttls() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = ProviderCatalogCache::open(dir.path());
        let probe = sample_probe(vec!["m1", "m2"]);
        let payload = cache.record_probe("codex", &probe, 1_000).unwrap();
        payload.write().unwrap();

        let raw = std::fs::read_to_string(dir.path().join(CACHE_FILE)).unwrap();
        assert!(
            !raw.contains("person@example.com"),
            "raw email must never be stored in catalog cache"
        );

        let reloaded = ProviderCatalogCache::open(dir.path());
        let entry = reloaded.get("codex").expect("cached entry reloaded");
        assert_eq!(entry.models.len(), 2);
        assert_eq!(entry.ttl_ms(), STEADY_TTL_MS);
        assert!(entry.is_fresh(1_000 + STEADY_TTL_MS - 1));
        assert!(!entry.is_fresh(1_000 + STEADY_TTL_MS));

        let single = sample_probe(vec!["default"]);
        let mut single_cache = ProviderCatalogCache::open(dir.path());
        let _ = single_cache.record_probe("pi", &single, 5_000);
        let pi_entry = single_cache.get("pi").unwrap();
        assert_eq!(pi_entry.ttl_ms(), PROVISIONAL_TTL_MS);
    }

    #[test]
    fn disk_cache_filters_disallowed_service_tiers_for_guarded_model_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let disk = serde_json::json!({
            "version": 1,
            "entries": { "codex": {
                "fetchedAt": "2026-12-11T00:00:00Z", "fetchedAtMs": 1000,
                "models": [{
                    "slug": "gpt-6.3-astra", "name": "GPT-6.3-Astra", "isCustom": false,
                    "capabilities": {
                        "supportsFastMode": true,
                        "optionDescriptors": [
                            {"type": "select", "id": "serviceTier", "label": "Service Tier", "currentValue": "priority",
                             "options": [{"id": "default", "label": "Standard"}, {"id": "priority", "label": "Priority", "isDefault": true}, {"id": "fast", "label": "Fast"}]},
                            {"type": "boolean", "id": "fastMode", "label": "Fast", "currentValue": true}
                        ]
                    }
                }]
            }}
        });
        std::fs::write(
            dir.path().join(CACHE_FILE),
            serde_json::to_vec(&disk).unwrap(),
        )
        .unwrap();
        let reloaded = ProviderCatalogCache::open(dir.path());
        let caps = reloaded.get("codex").unwrap().models[0]
            .capabilities
            .as_ref()
            .unwrap();
        assert_eq!(caps.supports_fast_mode, None);
        let descs = caps.option_descriptors.as_deref().unwrap();
        assert_eq!(descs.len(), 1);
        match &descs[0] {
            goat2_contracts::ProviderOptionDescriptor::Select {
                id,
                options,
                current_value,
                ..
            } => {
                assert_eq!(
                    (id.as_str(), current_value.as_deref(), options.len()),
                    ("serviceTier", Some("default"), 1)
                );
                assert_eq!(
                    (options[0].id.as_str(), options[0].is_default),
                    ("default", Some(true))
                );
            }
            other => panic!("unexpected descriptor: {other:?}"),
        }
    }
}
