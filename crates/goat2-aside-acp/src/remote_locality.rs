use std::collections::HashMap;
#[cfg(test)]
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::errors::AsideError;

use super::{RemoteControlClient, RemoteHostInfo, validate_path_segment};

const INCOMPLETE_IDENTITY_RETRY_TTL: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct CachedHostLocality {
    hosts: Vec<RemoteHostInfo>,
    results: HashMap<String, HostLocality>,
    identity_complete: bool,
}

impl RemoteControlClient {
    #[cfg(test)]
    fn with_local_identity_probe(
        mut self,
        probe: impl Fn() -> LocalMachineIdentity + Send + Sync + 'static,
    ) -> Self {
        self.local_identity_probe = Some(Arc::new(probe));
        self
    }

    pub(super) fn probe_local_identity(&self) -> LocalMachineIdentity {
        #[cfg(test)]
        if let Some(ref probe) = self.local_identity_probe {
            return probe();
        }
        LocalMachineIdentity::current()
    }

    pub(super) async fn probe_local_identity_async(&self) -> LocalMachineIdentity {
        let client = self.clone();
        tokio::task::spawn_blocking(move || client.probe_local_identity())
            .await
            .unwrap_or_default()
    }

    pub(super) fn force_reprobe_local_identity(&self) -> LocalMachineIdentity {
        #[cfg(test)]
        if let Some(ref probe) = self.local_identity_probe {
            return probe();
        }
        LocalMachineIdentity::force_reprobe()
    }

    pub(super) async fn force_reprobe_local_identity_async(&self) -> LocalMachineIdentity {
        let client = self.clone();
        tokio::task::spawn_blocking(move || client.force_reprobe_local_identity())
            .await
            .unwrap_or_default()
    }

    pub(super) fn cached_locality_is_complete(&self) -> bool {
        self.host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .identity_complete
    }

    pub(super) fn record_host_locality_with(
        &self,
        hosts: &[RemoteHostInfo],
        local: &LocalMachineIdentity,
    ) {
        let mut cache = self
            .host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        cache.hosts = hosts.to_vec();
        reclassify_cache(&mut cache, self.preferred_host.as_deref(), local);
    }

    fn reclassify_cached_hosts(&self, local: &LocalMachineIdentity) {
        let mut cache = self
            .host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        reclassify_cache(&mut cache, self.preferred_host.as_deref(), local);
    }

    pub(crate) fn claim_generic_machine_name_notice(&self) -> bool {
        !self.generic_name_warned.swap(true, Ordering::AcqRel)
    }

    pub(crate) async fn host_locality(&self, host_id: &str) -> HostLocality {
        if self
            .preferred_host
            .as_deref()
            .is_some_and(|pref| pref.trim().eq_ignore_ascii_case("remote"))
        {
            return HostLocality::Unconfirmed;
        }
        let cached = {
            let cache = self
                .host_locality
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            cache
                .results
                .get(host_id)
                .copied()
                .map(|status| (status, cache.identity_complete))
        };
        if let Some((status, complete)) = cached {
            if complete {
                return status;
            }
            let local = self.probe_local_identity_async().await;
            self.reclassify_cached_hosts(&local);
            return self
                .host_locality
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .results
                .get(host_id)
                .copied()
                .unwrap_or(HostLocality::Unconfirmed);
        }
        if tokio::time::timeout(Duration::from_secs(5), self.list_hosts())
            .await
            .ok()
            .and_then(Result::ok)
            .is_none()
        {
            return HostLocality::Unconfirmed;
        }
        self.host_locality
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .results
            .get(host_id)
            .copied()
            .unwrap_or(HostLocality::Unconfirmed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostLocality {
    ConfirmedLocal,
    OmittedGenericMachineName,
    Unconfirmed,
}

impl HostLocality {
    pub(crate) fn is_confirmed_local(self) -> bool {
        self == Self::ConfirmedLocal
    }

    pub(crate) fn is_generic_machine_name(self) -> bool {
        self == Self::OmittedGenericMachineName
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct LocalMachineIdentity {
    names: Vec<String>,
    generic_names: Vec<String>,
    complete: bool,
}

struct CachedLocalIdentity {
    identity: LocalMachineIdentity,
    probed_at: Instant,
}

struct LocalIdentityCache {
    state: Mutex<Option<CachedLocalIdentity>>,
    retry_ttl: Duration,
}

impl LocalIdentityCache {
    fn new(retry_ttl: Duration) -> Self {
        Self {
            state: Mutex::new(None),
            retry_ttl,
        }
    }

    fn get_or_probe(
        &self,
        now: Instant,
        bypass_ttl: bool,
        probe: impl FnOnce() -> LocalMachineIdentity,
    ) -> LocalMachineIdentity {
        {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = guard.as_ref()
                && (cached.identity.complete
                    || (!bypass_ttl
                        && now.saturating_duration_since(cached.probed_at) < self.retry_ttl))
            {
                return cached.identity.clone();
            }
        }
        let probed = probe();
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = guard.as_ref()
            && existing.identity.complete
        {
            return existing.identity.clone();
        }
        *guard = Some(CachedLocalIdentity {
            identity: probed.clone(),
            probed_at: now,
        });
        probed
    }
}

fn reclassify_cache(
    cache: &mut CachedHostLocality,
    preferred_host: Option<&str>,
    local: &LocalMachineIdentity,
) {
    let hosts = cache.hosts.clone();
    cache.results.clear();
    for host in &hosts {
        let status = classify_host_locality_in(host, &hosts, preferred_host, local);
        cache.results.insert(host.id.clone(), status);
    }
    cache.identity_complete = local.is_complete();
}

impl LocalMachineIdentity {
    fn shared_cache() -> &'static LocalIdentityCache {
        static LOCAL: OnceLock<LocalIdentityCache> = OnceLock::new();
        LOCAL.get_or_init(|| LocalIdentityCache::new(INCOMPLETE_IDENTITY_RETRY_TTL))
    }

    pub(super) fn current() -> Self {
        Self::shared_cache().get_or_probe(Instant::now(), false, Self::detect)
    }

    pub(super) fn force_reprobe() -> Self {
        Self::shared_cache().get_or_probe(Instant::now(), true, Self::detect)
    }

    pub(super) fn is_complete(&self) -> bool {
        self.complete
    }

    #[cfg(test)]
    fn from_names_with_complete(raw: &[&str], complete: bool) -> Self {
        let mut identity = Self {
            complete,
            ..Self::default()
        };
        for item in raw {
            identity.push(Some(item));
        }
        identity
    }

    fn push(&mut self, raw: Option<&str>) {
        let Some(norm) = raw.and_then(canonical_raw_name) else {
            return;
        };
        if is_generic_machine_name(&norm) {
            let key = canonical_generic_key(&norm);
            if !self.generic_names.contains(&key) {
                self.generic_names.push(key);
            }
        } else if !self.names.contains(&norm) {
            self.names.push(norm);
        }
    }

    fn detect() -> Self {
        let mut identity = Self {
            complete: true,
            ..Self::default()
        };
        let os_name = os_hostname();
        if os_name.is_none() {
            identity.complete = false;
        }
        identity.push(os_name.as_deref());
        #[cfg(target_os = "macos")]
        {
            for key in ["LocalHostName", "ComputerName"] {
                match read_macos_scutil(key) {
                    ScutilProbe::Value(val) => identity.push(Some(&val)),
                    ScutilProbe::NotSet => {}
                    ScutilProbe::TransientFailure => identity.complete = false,
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            identity.push(read_linux_pretty_hostname().as_deref());
        }
        identity
    }

    fn matches(&self, candidate: &str) -> bool {
        normalize_machine_name(candidate).is_some_and(|norm| self.names.contains(&norm))
    }

    fn matches_generic(&self, candidate: &str) -> bool {
        canonical_raw_name(candidate).is_some_and(|norm| {
            is_generic_machine_name(&norm)
                && self.generic_names.contains(&canonical_generic_key(&norm))
        })
    }
}

fn canonical_raw_name(raw: &str) -> Option<String> {
    let lower = raw
        .trim()
        .trim_end_matches('.')
        .replace('\u{a0}', " ")
        .to_lowercase();
    let stripped = lower.strip_suffix(".local").unwrap_or(&lower).trim();
    (!stripped.is_empty()).then(|| stripped.to_owned())
}

fn canonical_generic_key(normalized: &str) -> String {
    normalized.replace('-', " ")
}

fn normalize_machine_name(raw: &str) -> Option<String> {
    let norm = canonical_raw_name(raw)?;
    if is_generic_machine_name(&norm) {
        return None;
    }
    Some(norm)
}

fn is_generic_machine_name(normalized: &str) -> bool {
    matches!(
        normalized,
        "localhost"
            | "localhost.localdomain"
            | "127.0.0.1"
            | "::1"
            | "mac"
            | "macbook"
            | "macbook pro"
            | "macbook-pro"
            | "macbook air"
            | "macbook-air"
            | "imac"
            | "mac mini"
            | "mac-mini"
            | "mac studio"
            | "mac-studio"
            | "mac pro"
            | "mac-pro"
            | "desktop"
            | "laptop"
            | "pc"
            | "computer"
            | "unknown"
    )
}

fn os_hostname() -> Option<String> {
    #[cfg(unix)]
    {
        let mut buf = [0u8; 256];
        // SAFETY: `gethostname` writes at most `buf.len()` bytes into `buf`.
        if unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } != 0 {
            return None;
        }
        let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
        let name = String::from_utf8_lossy(&buf[..end]).trim().to_owned();
        (!name.is_empty()).then_some(name)
    }
    #[cfg(windows)]
    {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
enum ScutilProbe {
    Value(String),
    NotSet,
    TransientFailure,
}

#[cfg(target_os = "macos")]
fn read_macos_scutil(key: &str) -> ScutilProbe {
    use std::io::Read;
    use std::process::{Command, Stdio};

    use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};

    let mut cmd = Command::new("/usr/sbin/scutil");
    cmd.no_console_window();
    cmd.args(["--get", key])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let Ok(mut child) = spawn_locked(|| cmd.spawn()) else {
        return ScutilProbe::TransientFailure;
    };
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if status.success() {
                    let mut out = String::new();
                    let Some(mut stdout) = child.stdout.take() else {
                        return ScutilProbe::TransientFailure;
                    };
                    if stdout.read_to_string(&mut out).is_err() {
                        return ScutilProbe::TransientFailure;
                    }
                    let trimmed = out.trim();
                    return if trimmed.is_empty() {
                        ScutilProbe::NotSet
                    } else {
                        ScutilProbe::Value(trimmed.to_owned())
                    };
                }
                let mut err = String::new();
                if let Some(mut stderr) = child.stderr.take() {
                    let _ = stderr.read_to_string(&mut err);
                }
                return if err.to_ascii_lowercase().contains("not set") {
                    ScutilProbe::NotSet
                } else {
                    ScutilProbe::TransientFailure
                };
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return ScutilProbe::TransientFailure;
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn read_linux_pretty_hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/machine-info").ok()?;
    for line in raw.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("PRETTY_HOSTNAME=") else {
            continue;
        };
        let val = rest.trim();
        let unquoted = if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            &val[1..val.len() - 1]
        } else {
            val
        };
        let clean = unquoted.trim();
        if !clean.is_empty() {
            return Some(clean.to_owned());
        }
    }
    None
}

fn host_matches_local_name(host: &RemoteHostInfo, local: &LocalMachineIdentity) -> bool {
    if let Some(hostname) = host
        .hostname
        .as_deref()
        .filter(|value| normalize_machine_name(value).is_some())
    {
        return local.matches(hostname);
    }
    host.device_name
        .as_deref()
        .is_some_and(|name| local.matches(name))
}

fn host_matches_generic_local_name(host: &RemoteHostInfo, local: &LocalMachineIdentity) -> bool {
    if !local.complete || !local.names.is_empty() {
        return false;
    }
    if host
        .hostname
        .as_deref()
        .is_some_and(|value| normalize_machine_name(value).is_some())
        || host
            .device_name
            .as_deref()
            .is_some_and(|value| normalize_machine_name(value).is_some())
    {
        return false;
    }
    host.hostname
        .as_deref()
        .is_some_and(|value| local.matches_generic(value))
        || host
            .device_name
            .as_deref()
            .is_some_and(|name| local.matches_generic(name))
}

pub(super) fn classify_host_locality_in(
    host: &RemoteHostInfo,
    all_hosts: &[RemoteHostInfo],
    preferred_host: Option<&str>,
    local: &LocalMachineIdentity,
) -> HostLocality {
    if preferred_host.is_some_and(|pref| pref.trim().eq_ignore_ascii_case("remote")) {
        return HostLocality::Unconfirmed;
    }
    if host.is_local == Some(false) {
        return HostLocality::Unconfirmed;
    }
    let is_explicit_local = host.is_local == Some(true) || host.id.eq_ignore_ascii_case("local");
    let other_explicit_local = all_hosts.iter().any(|other| {
        other.id != host.id
            && (other.is_local == Some(true) || other.id.eq_ignore_ascii_case("local"))
    });
    if other_explicit_local {
        return HostLocality::Unconfirmed;
    }
    if is_explicit_local {
        if let Some(hostname) = host
            .hostname
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            return if local.matches(hostname) || local.matches_generic(hostname) {
                HostLocality::ConfirmedLocal
            } else {
                HostLocality::Unconfirmed
            };
        }
        return HostLocality::ConfirmedLocal;
    }
    if host_matches_local_name(host, local) {
        let matching_hosts = all_hosts
            .iter()
            .filter(|candidate| {
                candidate.is_local != Some(false) && host_matches_local_name(candidate, local)
            })
            .count();
        return if matching_hosts == 1 {
            HostLocality::ConfirmedLocal
        } else {
            HostLocality::Unconfirmed
        };
    }
    if host_matches_generic_local_name(host, local) {
        return HostLocality::OmittedGenericMachineName;
    }
    HostLocality::Unconfirmed
}

pub(super) fn resolve_local_host_id(
    hosts: &[RemoteHostInfo],
    online: &[&RemoteHostInfo],
    local: &LocalMachineIdentity,
) -> Result<String, AsideError> {
    if let Some(found) = online
        .iter()
        .find(|h| classify_host_locality_in(h, hosts, Some("local"), local).is_confirmed_local())
    {
        validate_path_segment("host_id", &found.id)?;
        return Ok(found.id.clone());
    }
    if let Some(found) = hosts
        .iter()
        .find(|h| classify_host_locality_in(h, hosts, Some("local"), local).is_confirmed_local())
    {
        if !found.remote_control_enabled {
            return Err(AsideError::remote_unavailable(
                "HOST_DISABLED",
                "Remote Control is disabled on the local Aside host.",
            ));
        }
        if !found.online {
            return Err(AsideError::remote_unavailable(
                "HOST_OFFLINE",
                "The local Aside host is currently offline.",
            ));
        }
    }
    if online.is_empty() {
        return Err(AsideError::remote_unavailable(
            "NO_ONLINE_HOST",
            "No online Aside host with Remote Control enabled was found.",
        ));
    }
    if !local.is_complete() {
        return Err(AsideError::remote_unavailable(
            "HOST_FORBIDDEN",
            "Configured Aside host 'local' could not read this computer's name in time to confirm local identity. Retry or configure an explicit Aside host ID.",
        ));
    }
    if online.iter().any(|h| {
        classify_host_locality_in(h, hosts, Some("local"), local).is_generic_machine_name()
    }) {
        return Err(AsideError::remote_unavailable(
            "HOST_FORBIDDEN",
            "Configured Aside host 'local' could not confirm this machine because it uses a generic default name. Give this computer a unique name in System Settings, then start a new thread or restart GOAT, or configure an explicit Aside host ID.",
        ));
    }
    Err(AsideError::remote_unavailable(
        "HOST_FORBIDDEN",
        "Configured Aside host 'local' could not find a confirmed local online host. Start Aside on this machine with Remote Control enabled, or configure an explicit Aside host ID.",
    ))
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use axum::routing::{get, post};
    use axum::{Json, Router};
    use serde_json::json;

    use super::HostLocality::{
        ConfirmedLocal as Loc, OmittedGenericMachineName as Gen, Unconfirmed as Unk,
    };
    use super::*;
    use crate::config::AsideAcpConfig;

    fn mk(id: &str, name: Option<&str>, hn: Option<&str>, loc: Option<bool>) -> RemoteHostInfo {
        RemoteHostInfo {
            id: id.into(),
            device_name: name.map(str::to_owned),
            hostname: hn.map(str::to_owned),
            is_local: loc,
            online: true,
            remote_control_enabled: true,
        }
    }

    #[test]
    fn host_locality_confirmation_is_strict_and_fail_closed() {
        let id = LocalMachineIdentity::from_names_with_complete;
        let cls = classify_host_locality_in;
        let one = |h: RemoteHostInfo, i: &LocalMachineIdentity| cls(&h, from_ref(&h), None, i);
        let loc = id(&["juns-studio.local", "Jun's Mac Studio"], true);
        let mix = id(&["Mac", "Jun's Studio"], true);
        let gid = id(&["MacBook-Pro.local", "localhost"], true);
        let ginc = id(&["MacBook-Pro.local"], false);
        let rem = mk("r", Some("office-mac"), None, None);
        let mine = mk("l", Some("juns-studio"), None, None);
        let pair = [rem.clone(), mine.clone()];
        let da = mk("a", Some("Jun's Mac Studio"), None, None);
        let db = mk("b", Some("Jun's Mac Studio"), None, None);
        let fl = mk("1", Some("o"), None, Some(true));
        let fr = mk("2", Some("juns-studio"), None, Some(false));
        let fl2 = mk("3", Some("o2"), None, Some(true));
        let flags = [fl.clone(), fr.clone()];

        assert_eq!(cls(&mine, &pair, None, &loc), Loc);
        assert_eq!(cls(&rem, &pair, None, &loc), Unk);
        assert_eq!(cls(&mine, &pair, Some("remote"), &loc), Unk);
        assert_eq!(one(mk("x", None, None, None), &loc), Unk);
        assert_eq!(
            one(mk("g", Some("MacBook\u{a0}Pro"), None, None), &gid),
            Gen
        );
        assert_eq!(
            one(mk("gr", Some("MacBook Pro"), None, Some(false)), &gid),
            Unk
        );
        assert_eq!(
            one(mk("g", Some("MacBook\u{a0}Pro"), None, None), &ginc),
            Unk
        );
        assert_eq!(
            one(
                mk(
                    "local",
                    Some("MacBook Pro"),
                    Some("MacBook-Pro.local"),
                    Some(true)
                ),
                &gid
            ),
            Loc
        );
        assert_eq!(
            one(mk("lh", Some("office-mac"), Some("localhost"), None), &gid),
            Unk
        );
        assert_eq!(one(mk("mac", Some("Mac"), None, None), &mix), Unk);
        assert_eq!(cls(&da, &[da.clone(), db], None, &loc), Unk);
        assert_eq!(cls(&fl, &flags, None, &loc), Loc);
        assert_eq!(cls(&fr, &flags, None, &loc), Unk);
        assert_eq!(cls(&fl, &[fl.clone(), fl2], None, &loc), Unk);
        assert_eq!(
            one(
                mk("c", Some("juns-studio"), Some("other.local"), Some(true)),
                &loc
            ),
            Unk
        );
        assert_eq!(
            one(
                mk("m", Some("juns-studio"), Some("other.local"), None),
                &loc
            ),
            Unk
        );

        let parsed: Vec<RemoteHostInfo> = serde_json::from_value(json!([{
            "id": "h1", "deviceName": "juns-studio", "hostname": 12345, "isLocal": "yes", "online": true, "remoteControlEnabled": true
        }]))
        .expect("parse");
        assert!(parsed.len() == 1 && parsed[0].hostname.is_none() && parsed[0].is_local.is_none());
    }

    #[test]
    fn incomplete_identity_cache_retries_after_ttl_and_freezes_once_complete() {
        let (s, t0, n) = (Duration::from_secs, Instant::now(), AtomicUsize::new(0));
        let cache = LocalIdentityCache::new(s(5));
        let run = |dt, bypass, raw: &[&str], ok| {
            cache.get_or_probe(t0 + s(dt), bypass, || {
                n.fetch_add(1, Ordering::SeqCst);
                LocalMachineIdentity::from_names_with_complete(raw, ok)
            })
        };
        let cnt = || n.load(Ordering::SeqCst);
        assert!(!run(0, false, &[], false).is_complete() && cnt() == 1);
        assert!(!run(2, false, &["juns-studio"], true).is_complete() && cnt() == 1);
        let rec = run(5, false, &["juns-studio"], true);
        assert!(rec.is_complete() && rec.matches("juns-studio") && cnt() == 2);
        assert!(run(600, true, &["other"], true).matches("juns-studio") && cnt() == 2);
    }

    #[tokio::test]
    async fn client_reprobes_cached_hosts_after_incomplete_identity_and_guards_explicit_local() {
        let app = Router::new()
            .route("/remote/hosts", get(|| async { Json(json!({ "hosts": [{ "id": "host-local", "deviceName": "juns-studio", "online": true, "remoteControlEnabled": true }] })) }))
            .route("/billing/v2/subscription", get(|| async { Json(json!({})) }))
            .route("/remote/hosts/{host}/trpc/{name}", post(|| async { Json(json!({ "result": [{ "id": "normal", "name": "Normal", "provider": "aside" }] })) }));
        let ln = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = ln.local_addr().unwrap();
        let srv = tokio::spawn(async move { drop(axum::serve(ln, app).await) });
        let mut cfg = AsideAcpConfig::from_env();
        cfg.api_url = format!("http://{addr}");
        cfg.api_token = Some("tok".into());
        cfg.host = Some("local".into());
        let mk_c = |limit: usize| {
            let calls = Arc::new(AtomicUsize::new(0));
            let pc = Arc::clone(&calls);
            let c = RemoteControlClient::from_config(&cfg)
                .unwrap()
                .with_local_identity_probe(move || {
                    let ok = pc.fetch_add(1, Ordering::SeqCst) >= limit;
                    let names: &[&str] = if ok { &["juns-studio"] } else { &[] };
                    LocalMachineIdentity::from_names_with_complete(names, ok)
                });
            (calls, c)
        };
        let (calls, client) = mk_c(2);
        assert_eq!(client.probe_catalog().await.unwrap().0, "host-local");
        assert!(calls.load(Ordering::SeqCst) >= 3);
        let err = mk_c(99).1.discover_host_id().await.unwrap_err();
        assert!(err.to_string().contains("name"));
        srv.abort();
        let (calls2, client2) = mk_c(1);
        let mine = mk("host-local", Some("juns-studio"), None, None);
        let first = client2.probe_local_identity();
        client2.record_host_locality_with(from_ref(&mine), &first);
        assert_eq!(client2.host_locality("host-local").await, Loc);
        assert!(calls2.load(Ordering::SeqCst) >= 2);
        let r1 = mk("r1", Some("juns-studio"), None, Some(false));
        let r2 = mk("r2", Some("office-mac"), None, None);
        let unk = mk("unk", None, None, None);
        let res = |h: &[RemoteHostInfo]| client.resolve_host_id_from(h);
        for bad in [vec![r1.clone()], vec![r2.clone()], vec![unk]] {
            assert!(res(&bad).unwrap_err().to_string().contains("local"));
        }
        let mut off = mine.clone();
        off.online = false;
        assert!(res(&[r2.clone(), off]).is_err());
        assert_eq!(res(&[r1, mine]).unwrap(), "host-local");
        assert_eq!(
            res(&[r2, mk("flag", Some("any"), None, Some(true))]).unwrap(),
            "flag"
        );
    }
}
