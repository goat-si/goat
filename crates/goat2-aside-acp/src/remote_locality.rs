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
        cache.results.clear();
        for host in hosts {
            let status =
                classify_host_locality_in(host, hosts, self.preferred_host.as_deref(), local);
            cache.results.insert(host.id.clone(), status);
        }
        cache.identity_complete = local.is_complete();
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
                .map(|status| (status, cache.identity_complete, cache.hosts.clone()))
        };
        if let Some((status, complete, hosts)) = cached {
            if complete {
                return status;
            }
            let local = self.probe_local_identity_async().await;
            self.record_host_locality_with(&hosts, &local);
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
        probe: impl FnOnce() -> LocalMachineIdentity,
    ) -> LocalMachineIdentity {
        {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = guard.as_ref()
                && (cached.identity.complete
                    || now.saturating_duration_since(cached.probed_at) < self.retry_ttl)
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

impl LocalMachineIdentity {
    pub(super) fn current() -> Self {
        static LOCAL: OnceLock<LocalIdentityCache> = OnceLock::new();
        LOCAL
            .get_or_init(|| LocalIdentityCache::new(INCOMPLETE_IDENTITY_RETRY_TTL))
            .get_or_probe(Instant::now(), Self::detect)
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
    if !local.complete {
        return false;
    }
    if host
        .hostname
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
            if local.matches(hostname) {
                return HostLocality::ConfirmedLocal;
            }
            if local.complete && local.matches_generic(hostname) {
                return HostLocality::OmittedGenericMachineName;
            }
            return HostLocality::Unconfirmed;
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
    if online.iter().any(|h| {
        classify_host_locality_in(h, hosts, Some("local"), local).is_generic_machine_name()
    }) {
        return Err(AsideError::remote_unavailable(
            "HOST_FORBIDDEN",
            "Configured Aside host 'local' could not confirm this machine because it uses a generic default name. Give this computer a unique name in System Settings or configure an explicit Aside host ID.",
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

    use serde_json::json;

    use super::HostLocality::{
        ConfirmedLocal as Local, OmittedGenericMachineName as Generic, Unconfirmed as Unk,
    };
    use super::*;
    use crate::config::AsideAcpConfig;

    fn mk_host(
        id: &str,
        name: Option<&str>,
        hn: Option<&str>,
        loc: Option<bool>,
    ) -> RemoteHostInfo {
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
        let id = |raw: &[&str], ok| LocalMachineIdentity::from_names_with_complete(raw, ok);
        let cls = classify_host_locality_in;
        let local = id(&["juns-studio.local", "Jun's Mac Studio"], true);
        let rem = mk_host("host-r", Some("office-mac"), None, None);
        let mine = mk_host("host-l", Some("juns-studio"), None, None);
        let pair = [rem.clone(), mine.clone()];
        let un = mk_host("host-x", None, None, None);
        let gen_id = id(&["MacBook-Pro.local", "localhost"], true);
        let gen_inc = id(&["MacBook-Pro.local"], false);
        let gen_h = mk_host("host-g", Some("MacBook\u{a0}Pro"), None, None);
        let gen_r = mk_host("host-gr", Some("MacBook Pro"), None, Some(false));
        let dup_a = mk_host("host-a", Some("Jun's Mac Studio"), None, None);
        let dup_b = mk_host("host-b", Some("Jun's Mac Studio"), None, None);
        let f_loc = mk_host("host-1", Some("other"), None, Some(true));
        let f_rem = mk_host("host-2", Some("juns-studio"), None, Some(false));
        let f_loc2 = mk_host("host-3", Some("other-2"), None, Some(true));
        let conf = mk_host(
            "host-c",
            Some("juns-studio"),
            Some("other.local"),
            Some(true),
        );
        let mis = mk_host("host-m", Some("juns-studio"), Some("other.local"), None);

        assert_eq!(cls(&mine, &pair, None, &local), Local);
        assert_eq!(cls(&rem, &pair, None, &local), Unk);
        assert_eq!(cls(&mine, &pair, Some("remote"), &local), Unk);
        assert_eq!(cls(&un, from_ref(&un), None, &local), Unk);
        assert_eq!(cls(&gen_h, from_ref(&gen_h), None, &gen_id), Generic);
        assert_eq!(cls(&gen_r, from_ref(&gen_r), None, &gen_id), Unk);
        assert_eq!(cls(&gen_h, from_ref(&gen_h), None, &gen_inc), Unk);
        assert_eq!(cls(&dup_a, &[dup_a.clone(), dup_b], None, &local), Unk);
        let flags = [f_loc.clone(), f_rem.clone()];
        assert_eq!(cls(&f_loc, &flags, None, &local), Local);
        assert_eq!(cls(&f_rem, &flags, None, &local), Unk);
        assert_eq!(cls(&f_loc, &[f_loc.clone(), f_loc2], None, &local), Unk);
        assert_eq!(cls(&conf, from_ref(&conf), None, &local), Unk);
        assert_eq!(cls(&mis, from_ref(&mis), None, &local), Unk);

        let parsed: Vec<RemoteHostInfo> = serde_json::from_value(json!([{
            "id": "host-1", "deviceName": "juns-studio", "hostname": 12345,
            "isLocal": "yes", "online": true, "remoteControlEnabled": true
        }]))
        .expect("lenient parse");
        assert_eq!(
            (parsed.len(), &parsed[0].hostname, parsed[0].is_local),
            (1, &None, None)
        );
    }

    #[test]
    fn incomplete_identity_cache_retries_after_ttl_and_freezes_once_complete() {
        let s = Duration::from_secs;
        let cache = LocalIdentityCache::new(s(5));
        let t0 = Instant::now();
        let n = AtomicUsize::new(0);
        let run = |dt, raw: &[&str], ok| {
            cache.get_or_probe(t0 + s(dt), || {
                n.fetch_add(1, Ordering::SeqCst);
                LocalMachineIdentity::from_names_with_complete(raw, ok)
            })
        };
        assert!(!run(0, &[], false).is_complete() && n.load(Ordering::SeqCst) == 1);
        assert!(!run(2, &["juns-studio"], true).is_complete() && n.load(Ordering::SeqCst) == 1);
        let rec = run(5, &["juns-studio"], true);
        assert!(rec.is_complete() && rec.matches("juns-studio") && n.load(Ordering::SeqCst) == 2);
        assert!(run(600, &["other"], true).matches("juns-studio") && n.load(Ordering::SeqCst) == 2);
    }

    #[tokio::test]
    async fn client_reprobes_cached_hosts_after_incomplete_identity_and_guards_explicit_local() {
        let mut cfg = AsideAcpConfig::from_env();
        (cfg.api_token, cfg.host) = (Some("tok-test".into()), Some("local".into()));
        let calls = Arc::new(AtomicUsize::new(0));
        let pc = Arc::clone(&calls);
        let client = RemoteControlClient::from_config(&cfg)
            .expect("client")
            .with_local_identity_probe(move || {
                if pc.fetch_add(1, Ordering::SeqCst) == 0 {
                    LocalMachineIdentity::from_names_with_complete(&[], false)
                } else {
                    LocalMachineIdentity::from_names_with_complete(&["juns-studio"], true)
                }
            });
        let mine = mk_host("host-local", Some("juns-studio"), None, None);
        let r1 = mk_host("host-r1", Some("juns-studio"), None, Some(false));
        let r2 = mk_host("host-r2", Some("office-mac"), None, None);
        let unk = mk_host("host-unk", None, None, None);

        let first = client.probe_local_identity();
        client.record_host_locality_with(from_ref(&mine), &first);
        assert_eq!(client.host_locality("host-local").await, Local);
        assert!(calls.load(Ordering::SeqCst) >= 2);
        let res = |h: &[RemoteHostInfo]| client.resolve_host_id_from(h);
        for bad in [vec![r1.clone()], vec![r2.clone()], vec![unk]] {
            assert!(
                res(&bad)
                    .expect_err("fail closed")
                    .to_string()
                    .contains("local")
            );
        }
        let mut off = mine.clone();
        off.online = false;
        assert!(res(&[r2.clone(), off]).is_err());
        assert_eq!(res(&[r1, mine]).expect("ok"), "host-local");
        let flag = mk_host("host-flag", Some("any"), None, Some(true));
        assert_eq!(res(&[r2, flag]).expect("ok"), "host-flag");
    }
}
