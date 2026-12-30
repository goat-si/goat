//! Latest server and runtime version feed queries and short-lived version caching.

use super::super::*;

impl LiveFleetBackend {
    pub(in crate::service::fleet_updater) fn cached_version(
        &self,
        cache_key: &str,
    ) -> Option<Option<String>> {
        let guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        let (ts, val) = guard.get(cache_key)?;
        if ts.elapsed() < VERSION_CACHE_TTL {
            Some(val.clone())
        } else {
            None
        }
    }

    pub(in crate::service::fleet_updater) fn store_cached_version(
        &self,
        cache_key: String,
        value: Option<String>,
    ) {
        let mut guard = self.version_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, (ts, _)| ts.elapsed() < VERSION_CACHE_TTL);
        guard.insert(cache_key, (std::time::Instant::now(), value));
    }

    /// Fetches the latest `goat2-host` server version from `release_base_url`: a host feed's tag,
    /// or `latest`, `manifest.json` or `latest.json` under a base, as `goat2 update` resolves it
    /// (crate::update::release_source).
    pub async fn fetch_latest_server_version(&self) -> Option<String> {
        let base_raw = self.release_base_url.as_deref()?;
        let cache_key = format!("server:{base_raw}");
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit;
        }
        let source = crate::update::validate_release_base_url(base_raw).ok()?;
        let mut resolved = None;
        for (url, document) in crate::update::release_source::version_sources(&source) {
            let Some((200, body)) = fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await else {
                continue;
            };
            if let Some(version) = crate::update::release_source::version_from(document, &body) {
                resolved = Some(version);
                break;
            }
        }

        self.store_cached_version(cache_key, resolved.clone());
        resolved
    }

    /// Resolves the latest published version of a provider CLI or OpenCodex runtime on a machine
    /// of `platform` (only Antigravity's feed is per platform), or says why it cannot
    /// ([`crate::service::fleet_latest`]).
    pub async fn fetch_latest_runtime_version(
        &self,
        runtime: &str,
        platform: Option<RuntimePlatform>,
    ) -> Result<String, LatestVersionMiss> {
        let (cache_key, url_str, parse): (String, String, VersionParser) =
            match latest_version_source(runtime) {
                LatestVersionSource::None => return Err(LatestVersionMiss::NoFeed),
                LatestVersionSource::Npm(pkg) => {
                    // The registry this machine's npm uses (#4769), part of the cache key.
                    let base = self.npm_registry_base(pkg);
                    let encoded = pkg.replace('/', "%2f");
                    (
                        format!("runtime:{runtime}:{base}"),
                        format!("{base}/{encoded}/latest"),
                        |body| {
                            serde_json::from_slice::<serde_json::Value>(body)
                                .ok()
                                .and_then(|json| extract_json_version_field(&json))
                        },
                    )
                }
                LatestVersionSource::OpenCodexRelease => (
                    format!("runtime:{runtime}"),
                    self.opencodex_latest_url.clone(),
                    parse_opencodex_latest,
                ),
                LatestVersionSource::AgyManifest => {
                    let target =
                        agy_manifest_target(platform.ok_or(LatestVersionMiss::PlatformUnknown)?);
                    let base = self.agy_manifest_base_url.trim_end_matches('/');
                    (
                        format!("runtime:{runtime}:{target}"),
                        format!("{base}/{target}.json"),
                        parse_agy_manifest,
                    )
                }
            };
        if let Some(hit) = self.cached_version(&cache_key) {
            return hit.ok_or(LatestVersionMiss::FeedUnreachable);
        }
        let resolved = match url::Url::parse(&url_str) {
            Ok(url) => match fetch_bounded_text(&url, VERSION_FETCH_TIMEOUT).await {
                Some((200, body)) => parse(&body),
                _ => None,
            },
            Err(_) => None,
        };
        self.store_cached_version(cache_key, resolved.clone());
        resolved.ok_or(LatestVersionMiss::FeedUnreachable)
    }
}

pub(in crate::service::fleet_updater) fn same_version(a: &str, b: &str) -> bool {
    a.trim().trim_start_matches('v') == b.trim().trim_start_matches('v')
}
