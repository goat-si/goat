//! A project's repository identity (P1:281, GOAT 1 #3236 / P0-01.4): what the phone's project picker
//! and the sidebar group projects by (`origin.canonicalKey ?? canonicalKey`).
//!
//! Ported from GOAT v1 at `origin/dev` f61f7f93a5: `apps/server/src/project/RepositoryIdentityResolver.ts`
//! (remote choice and identity), `packages/shared/src/git.ts` (`parseGitRemoteRepository`,
//! `normalizeGitRemoteUrl`, `canonicalRepositoryPath`), `packages/shared/src/sourceControl.ts:5-10`
//! (`userlessScpRemoteHost`), `packages/source-control-core/src/shared/definition.ts:453-497` (`parseGitRemoteHost`)
//! and `:740-760` (registry `recognizeRemote` / `repositoryKeyFromRemote`),
//! `packages/source-control-core/src/server/SourceControlProvider.ts:106-121` (`repositoryPathFromRemoteUrl`), and the
//! hosts' `recognizeRemote` / `repositoryKeyFromRemote` (`packages/source-control-*/src/shared/definition.ts`, recognition
//! order from `packages/source-control-definitions/src/registry.ts`).
//!
//! GOAT 2 differences:
//! - GOAT 1 #3236: `git remote -v` prints URLs after `url.<base>.insteadOf` rewrites, which can put a credential
//!   (`https://x-access-token:<token>@host/`) into the identity every client receives. GOAT 2 builds the identity from
//!   the configured `remote.<name>.url` only and never keeps a printed URL: a remote whose configured URL is an insteadOf
//!   shorthand (`github:o/r`; v1 took the rewrite, which can carry a secret anywhere in the URL) or that has no
//!   configured URL gives no identity. Every URL kept loses its userinfo (an SSH login name too: it cannot be told apart
//!   from a token), query and fragment, in every remote syntax.
//! - Not ported yet: `ssh -G` host alias keys (v1 `sshResolvedRemoteUrl`) and bare repositories; both only change
//!   which key a repository gets, never what it exposes.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use goat2_contracts::{
    ProjectText, RepositoryIdentity, RepositoryIdentityLocator, RepositoryLocatorSource,
    RepositoryLocatorSourceKnown, RepositoryOrigin, SourceControlProviderKind,
};
use goat2_host_worktree::git::{Git, GitOptions, NON_INTERACTIVE_ENV};
use regex::Regex;

/// v1 `DEFAULT_POSITIVE_CACHE_TTL` (RepositoryIdentityResolver.ts:23): how long a found identity is kept before
/// the remote is read again.
pub const POSITIVE_TTL: Duration = Duration::from_secs(15 * 60);
/// v1 `DEFAULT_NEGATIVE_CACHE_TTL` (:24): how long "no identity" (or a failed read) is kept.
pub const NEGATIVE_TTL: Duration = Duration::from_secs(60);
/// v1 ProjectEnrichmentService `DEFAULT_CONCURRENCY` (:20).
pub const CONCURRENCY: usize = 4;
/// How long the folder existence check of a read may take before the read fails.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// At most this many existence checks may be outstanding in the process: a check that never returns
/// keeps its slot until it does. Above the two readers' CONCURRENCY together, so healthy reads never wait.
pub const MAX_OUTSTANDING_PROBES: usize = 8;

/// The existence checks still running, one per folder ([probe_dir]).
pub(crate) struct ProbeSlots {
    max: usize,
    outstanding: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<std::path::PathBuf>>>,
}

impl ProbeSlots {
    pub(crate) fn new(max: usize) -> Self {
        Self {
            max,
            outstanding: Default::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn outstanding(&self) -> usize {
        self.outstanding.lock().unwrap().len()
    }
}

static PROBES: LazyLock<ProbeSlots> = LazyLock::new(|| ProbeSlots::new(MAX_OUTSTANDING_PROBES));

/// Whether `path` is a folder, checked on a thread of its own and bounded by [PROBE_TIMEOUT]. A
/// filesystem call cannot be interrupted, so a check that never returns (a volume waiting for a
/// macOS permission prompt, P0 2026-12-05) keeps its thread and its slot until it does: a folder
/// with a check still running is not checked again, and with every slot taken a read fails at once.
/// The thread is a plain detached one, so stuck checks never take Tokio's blocking pool from other
/// work nor hold a runtime's shutdown.
pub(crate) async fn probe_dir(slots: &ProbeSlots, path: &Path) -> Result<bool, ResolveFailed> {
    {
        let mut outstanding = slots.outstanding.lock().unwrap_or_else(|e| e.into_inner());
        if outstanding.len() >= slots.max || !outstanding.insert(path.to_path_buf()) {
            return Err(ResolveFailed);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let probe = path.to_path_buf();
    let outstanding = slots.outstanding.clone();
    let spawned = std::thread::Builder::new()
        .name("goat2-dir-probe".into())
        .spawn(move || {
            #[cfg(test)]
            stuck_probe::wait(&probe);
            let is_dir = probe.is_dir();
            outstanding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&probe);
            let _ = tx.send(is_dir);
        });
    if spawned.is_err() {
        slots
            .outstanding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(path);
        return Err(ResolveFailed);
    }
    match tokio::time::timeout(PROBE_TIMEOUT, rx).await {
        Ok(Ok(is_dir)) => Ok(is_dir),
        _ => Err(ResolveFailed),
    }
}

/// Test-only: a folder whose existence check blocks, as on a volume that waits for a permission
/// prompt, until the test lets it go.
#[cfg(test)]
pub(crate) mod stuck_probe {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    pub(crate) static STUCK: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

    pub(crate) fn wait(path: &Path) {
        let until = Instant::now() + Duration::from_secs(60);
        while STUCK.lock().unwrap().iter().any(|p| p == path) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// A remote's host as v1 `parseGitRemoteHost` reads it: `host` keeps an HTTP port, `hostname` never does.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RemoteHost {
    host: String,
    hostname: String,
}

fn has_bracketed_host(text: &str) -> bool {
    let start = text.find("@[").map_or(0, |at| at + 1);
    text[start..].starts_with('[') && text.get(start + 1..).is_some_and(|rest| rest.contains(']'))
}

/// v1 `scpRemoteHost` (definition.ts:460-471): `user@host:path`, split as git's connect.c does.
fn scp_remote_host(remote: &str) -> Option<&str> {
    let colon = remote.find(':')?;
    if remote.contains("://") || remote.find('/').is_some_and(|slash| slash < colon) {
        return None;
    }
    let user_host = &remote[..colon];
    if has_bracketed_host(remote) || has_bracketed_host(user_host) {
        return None;
    }
    if user_host.starts_with('-') || remote[colon + 1..].starts_with('-') {
        return None;
    }
    let host = match user_host.rfind('@') {
        Some(at) if at > 0 => &user_host[at + 1..],
        _ => "",
    };
    (!host.trim().is_empty()).then_some(host)
}

/// v1 `userlessScpRemoteHost` (sourceControl.ts:5-10): `host:path` with no user.
fn userless_scp_remote_host(remote: &str) -> Option<&str> {
    static PATTERN: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([^@:/\\\s]{2,}):/?(?:[^/\s]| )+(?:/+(?:[^/\s]| )+)*/*$"));
    let trimmed = remote.trim();
    let caps = PATTERN.captures(trimmed)?;
    let host = caps.get(1)?;
    // v1's `(?!:)`: `host::path` is not this form.
    if trimmed[host.end() + 1..].starts_with(':') {
        return None;
    }
    Some(host.as_str())
}

/// v1 `parseGitRemoteHost` (definition.ts:474-497). None for a remote that names no host (a local path).
fn parse_git_remote_host(remote_url: &str) -> Option<RemoteHost> {
    let trimmed = remote_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host = match scp_remote_host(trimmed).or_else(|| userless_scp_remote_host(trimmed)) {
        Some(host) => host.to_lowercase(),
        None => {
            let url = url::Url::parse(trimmed).ok()?;
            let hostname = url.host_str()?.to_lowercase();
            match url.port() {
                Some(port) if url.scheme() != "ssh" => format!("{hostname}:{port}"),
                _ => hostname,
            }
        }
    };
    if host.is_empty() {
        return None;
    }
    let hostname = match url::Url::parse(&format!("https://{host}")) {
        Ok(url) => url.host_str().unwrap_or_default().to_lowercase(),
        Err(_) => {
            static PORT: LazyLock<Regex> = LazyLock::new(|| re(r":\d+$"));
            PORT.replace(&host, "").to_lowercase()
        }
    };
    Some(RemoteHost { host, hostname })
}

fn has_label(hostname: &str, label: &str) -> bool {
    hostname.split('.').any(|part| part == label)
}

/// The host kind the built-in definitions recognize, in v1's recognition order (registry.ts:30-38); "unknown" for a
/// host none claims (definition.ts:500-506).
fn recognize_host(remote: &RemoteHost) -> &'static str {
    let h = remote.hostname.as_str();
    if matches!(h, "git.cafe" | "staging.git.cafe") {
        "gitcafe"
    } else if h == "origin.cursor.com" {
        "cursor-origin"
    } else if h == "codeberg.org" || has_label(h, "forgejo") || has_label(h, "gitea") {
        "forgejo"
    } else if h == "github.com" || h.ends_with(".ghe.com") || has_label(h, "github") {
        "github"
    } else if h == "altssh.gitlab.com" || h == "gitlab.com" || has_label(h, "gitlab") {
        "gitlab"
    } else if is_azure_hostname(h) {
        "azure-devops"
    } else if h == "bitbucket.org" || h.ends_with(".bitbucket.org") || has_label(h, "bitbucket") {
        "bitbucket"
    } else {
        "unknown"
    }
}

/// v1 registry `recognizeRemote` (definition.ts:740-748): None when the remote names no host.
fn recognize_remote(remote_url: &str) -> Option<&'static str> {
    parse_git_remote_host(remote_url).map(|remote| recognize_host(&remote))
}

/// azure-devops definition.ts:22-28.
fn is_azure_hostname(hostname: &str) -> bool {
    hostname == "dev.azure.com"
        || hostname.ends_with(".dev.azure.com")
        || hostname.ends_with(".visualstudio.com")
}

/// JavaScript `decodeURIComponent`: None for a malformed escape or bytes that are not UTF-8.
fn decode_uri_component(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = segment.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// JavaScript `encodeURIComponent`.
fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// v1 `canonicalRepositoryPath` (git.ts:135-146).
fn canonical_repository_path(path: &str) -> String {
    path.split('/')
        .map(|segment| match decode_uri_component(segment) {
            Some(decoded) => encode_uri_component(&decoded.to_lowercase()).to_lowercase(),
            None => segment.to_lowercase(),
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn strip_git_suffix(path: &str) -> &str {
    let at = path.len().saturating_sub(4);
    if path.len() >= 4 && path.is_char_boundary(at) && path[at..].eq_ignore_ascii_case(".git") {
        &path[..path.len() - 4]
    } else {
        path
    }
}

/// v1 `lowerCaseRemote` (git.ts:148-150).
fn lower_case_remote(value: &str, drop_suffix: bool) -> String {
    let trimmed = value.trim().trim_end_matches('/');
    let kept = if drop_suffix {
        strip_git_suffix(trimmed)
    } else {
        trimmed
    };
    kept.to_lowercase()
}

/// v1 `parseGitRemoteRepository` (git.ts:157-205): host and repository path, lower case and without a port.
fn parse_git_remote_repository(value: &str, keep_git_suffix: bool) -> Option<(String, String)> {
    static URL_SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:ssh|https?|git)://"));
    static SCP: LazyLock<Regex> = LazyLock::new(|| {
        re(
            r"(?i)^(?:[^-@/\\:\s][^/\\:\s]*@)?(\[[0-9a-f:.]+\]|[^@:/\\\s\[\]]+):/?((?:[^/\s]| )+(?:/+(?:[^/\s]| )+)+)$",
        )
    });
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z]:"));
    static SLASHES: LazyLock<Regex> = LazyLock::new(|| re(r"/+"));
    let drop = |path: &str| -> String {
        if keep_git_suffix {
            path.to_owned()
        } else {
            strip_git_suffix(path).to_owned()
        }
    };
    let normalized = lower_case_remote(value, false);
    if URL_SCHEME.is_match(&normalized) {
        let url = url::Url::parse(&value.trim().to_lowercase()).ok()?;
        let path = canonical_repository_path(url.path().trim_end_matches('/'));
        let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
        if let Some(hostname) = url.host_str().filter(|h| !h.is_empty())
            && segments.len() > 1
        {
            return Some((
                hostname.to_owned(),
                drop(&segments.join("/")).trim_end_matches('/').to_owned(),
            ));
        }
    }
    if DRIVE.is_match(&normalized) {
        return None;
    }
    let caps = SCP.captures(&normalized)?;
    let scp_host = caps.get(1)?.as_str();
    let scp_path = caps.get(2)?.as_str();
    let path = drop(&canonical_repository_path(
        &SLASHES.replace_all(scp_path, "/"),
    ))
    .trim_end_matches('/')
    .to_owned();
    if !scp_host.starts_with('[') {
        return Some((scp_host.to_owned(), path));
    }
    let url = url::Url::parse(&format!("ssh://{scp_host}")).ok()?;
    Some((url.host_str()?.to_owned(), path))
}

/// v1 `normalizeGitRemoteUrl` (git.ts:212-225): `host/path`, or the remote without password, query and fragment.
fn normalize_git_remote_url(value: &str) -> String {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([a-z][a-z0-9+.-]*)://(?:([^/?#]*)@)?([^?#]*)"));
    if let Some((host, path)) = parse_git_remote_repository(value, false) {
        return format!("{host}/{path}");
    }
    let remote = lower_case_remote(value, true);
    let Some(caps) = URL.captures(&remote) else {
        return remote;
    };
    let scheme = caps.get(1).map_or("", |m| m.as_str());
    let userinfo = caps.get(2).map_or("", |m| m.as_str());
    let rest = caps.get(3).map_or("", |m| m.as_str());
    let user = userinfo.split(':').next().unwrap_or_default();
    let login = if scheme == "ssh" && !user.is_empty() {
        format!("{user}@")
    } else {
        String::new()
    };
    lower_case_remote(&format!("{scheme}://{login}{rest}"), true)
}

/// v1 registry `repositoryKeyFromRemote` (definition.ts:749-758) with the gitlab, bitbucket and azure-devops
/// spellings (their definition.ts:27-36, 29-38, 35-47).
fn repository_key_from_remote(remote_url: &str) -> String {
    static GITLAB_ALT_SSH: LazyLock<Regex> = LazyLock::new(|| re(r"^altssh\.gitlab\.com/(.+)$"));
    static BITBUCKET_SSH: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(?:alt)?ssh\.bitbucket\.org/([^/]+/[^/]+)$"));
    static AZURE_SSH: LazyLock<Regex> = LazyLock::new(|| {
        re(r"^(ssh\.dev\.azure\.com|vs-ssh\.visualstudio\.com)/v3/([^/]+)/([^/]+)/([^/]+)$")
    });
    let key = normalize_git_remote_url(remote_url);
    let Some((host, path)) = parse_git_remote_repository(remote_url, true) else {
        return key;
    };
    let written = format!("{host}/{path}");
    let drop_git = |key: String| key.strip_suffix(".git").map(str::to_owned).unwrap_or(key);
    if let Some(caps) = GITLAB_ALT_SSH.captures(&written) {
        return drop_git(format!("gitlab.com/{}", &caps[1]));
    }
    if let Some(caps) = BITBUCKET_SSH.captures(&written) {
        return drop_git(format!("bitbucket.org/{}", &caps[1]));
    }
    if let Some(caps) = AZURE_SSH.captures(&written) {
        let (organization, project, repository) = (&caps[2], &caps[3], &caps[4]);
        return if &caps[1] == "ssh.dev.azure.com" {
            format!("dev.azure.com/{organization}/{project}/_git/{repository}")
        } else {
            format!("{organization}.visualstudio.com/{project}/_git/{repository}")
        };
    }
    if is_azure_hostname(&host) {
        return written;
    }
    key
}

/// v1 `repositoryPathFromRemoteUrl` (SourceControlProvider.ts:106-121): the repository path as written.
fn repository_path_from_remote_url(url: &str) -> Option<String> {
    static URL_SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^(?:ssh|https?|git)://"));
    static QUERY: LazyLock<Regex> = LazyLock::new(|| re(r"[?#].*$"));
    const TAIL: &str = r"((?:[^/\s]+/)+[^/\s]+?)(?:\.git)?/?$";
    static SCP_USER: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^[^@/:\s]+@[^:/\s]+:/?{TAIL}")));
    static SCP_USERLESS: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^[^@:/\\\s]{{2,}}:/?{TAIL}")));
    static SCP_USERLESS_DOUBLE_COLON: LazyLock<Regex> =
        LazyLock::new(|| re(r"(?i)^[^@:/\\\s]{2,}::"));
    static WITH_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| re(&format!(r"(?i)^(?:ssh|https?|git)://[^/]+/{TAIL}")));
    let remote = url.trim();
    let trimmed = if URL_SCHEME.is_match(remote) {
        QUERY.replace(remote, "").into_owned()
    } else {
        remote.to_owned()
    };
    if trimmed.is_empty() {
        return None;
    }
    let caps = SCP_USER
        .captures(&trimmed)
        .or_else(|| {
            // v1's `(?!:)` after the userless host.
            (!SCP_USERLESS_DOUBLE_COLON.is_match(&trimmed))
                .then(|| SCP_USERLESS.captures(&trimmed))
                .flatten()
        })
        .or_else(|| WITH_SCHEME.captures(&trimmed))?;
    let path = caps.get(1)?.as_str().trim();
    (!path.is_empty()).then(|| path.to_owned())
}

/// v1 `repositoryPathOf` (RepositoryIdentityResolver.ts:147-157).
fn repository_path_of(canonical_key: &str, remote_url: &str) -> String {
    let canonical_path = canonical_key
        .split('/')
        .skip(1)
        .collect::<Vec<_>>()
        .join("/");
    let Some(display_path) = repository_path_from_remote_url(remote_url) else {
        return canonical_path;
    };
    let wanted = canonical_repository_path(&canonical_path);
    [display_path.clone(), format!("{display_path}.git")]
        .into_iter()
        .find(|path| canonical_repository_path(path) == wanted)
        .unwrap_or(canonical_path)
}

/// v1 `isLocalRemoteUrl` (:46-54): local paths would give unrelated repositories one identity.
fn is_local_remote_url(url: &str) -> bool {
    static FILE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^file:"));
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z][a-z0-9+.-]*://"));
    static DRIVE: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z]:[\\/]"));
    if FILE.is_match(url) {
        return true;
    }
    if SCHEME.is_match(url) {
        return false;
    }
    if DRIVE.is_match(url) {
        return true;
    }
    match (url.find(':'), url.find(['\\', '/'])) {
        (None, _) => true,
        (Some(colon), Some(slash)) => slash < colon,
        (Some(_), None) => false,
    }
}

/// v1 `isInsteadOfShorthand` (:57-62): `github:owner/repo` reads as scp syntax with a dotless host.
fn is_insteadof_shorthand(url: &str) -> bool {
    static SCHEME: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)^[a-z][a-z0-9+.-]*://"));
    !SCHEME.is_match(url) && parse_git_remote_host(url).is_some_and(|r| !r.hostname.contains('.'))
}

/// A remote URL with no credential (#3236, P0-01.4): userinfo, query and fragment go, in URL and scp syntax.
pub fn strip_remote_credentials(url: &str) -> String {
    static WITH_SCHEME: LazyLock<Regex> =
        LazyLock::new(|| re(r"^([a-zA-Z][a-zA-Z0-9+.-]*)://(?:[^/?#]*@)?([^/?#]*)([^?#]*)"));
    let trimmed = url.trim();
    if let Some(caps) = WITH_SCHEME.captures(trimmed) {
        return format!("{}://{}{}", &caps[1], &caps[2], &caps[3]);
    }
    // scp form '[user[:password]@]host:path': a query or fragment goes, then everything up to the last '@'
    // before the first '/'.
    let kept = trimmed
        .find(['?', '#'])
        .map_or(trimmed, |at| &trimmed[..at]);
    let path_start = kept.find('/').unwrap_or(kept.len());
    match kept[..path_start].rfind('@') {
        Some(at) => kept[at + 1..].to_owned(),
        None => kept.to_owned(),
    }
}

/// v1 `parseConfiguredRemoteUrls` (:66-74): the first configured URL of each remote (git fetches from it).
fn parse_configured_remote_urls(config: &str) -> Vec<(String, String)> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| re(r"^remote\.(\S+)\.url (.+)$"));
    let mut urls: Vec<(String, String)> = Vec::new();
    for line in config.split('\n') {
        if let Some(caps) = LINE.captures(line)
            && !urls.iter().any(|(name, _)| name == &caps[1])
        {
            urls.push((caps[1].to_owned(), caps[2].to_owned()));
        }
    }
    urls
}

/// v1 `parseRemoteFetchUrls` (:76-103) with the #3236 rule: only a configured URL is ever kept. A remote whose
/// configured URL is an insteadOf shorthand (the rewrite can put a secret anywhere in the URL, review R2) or that has
/// no configured URL (legacy remotes, a config read that failed) is skipped. Every URL kept is stripped of credentials.
fn parse_remote_fetch_urls(stdout: &str, configured: &[(String, String)]) -> Vec<(String, String)> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| re(r"^(\S+)\t(.+) \((fetch|push)\)(?:\s+\[[^\]]+\])?$"));
    let mut remotes: Vec<(String, String)> = Vec::new();
    for line in stdout.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some(caps) = LINE.captures(line) else {
            continue;
        };
        let (name, direction) = (&caps[1], &caps[3]);
        let configured_url = configured
            .iter()
            .find(|(configured_name, _)| configured_name == name)
            .map(|(_, url)| url.as_str());
        let Some(remote_url) = configured_url.filter(|url| !is_insteadof_shorthand(url)) else {
            continue;
        };
        if direction != "fetch"
            || name.is_empty()
            || remote_url.is_empty()
            || is_local_remote_url(remote_url)
        {
            continue;
        }
        let remote_url = strip_remote_credentials(remote_url);
        match remotes.iter_mut().find(|(existing, _)| existing == name) {
            Some(entry) => entry.1 = remote_url,
            None => remotes.push((name.to_owned(), remote_url)),
        }
    }
    remotes
}

fn remote_url<'a>(remotes: &'a [(String, String)], name: &str) -> Option<&'a str> {
    remotes
        .iter()
        .find(|(remote, _)| remote == name)
        .map(|(_, url)| url.as_str())
}

/// v1 `pickMarkedRemote` (:108-133): the remote `gh repo set-default` marked.
fn pick_marked_remote(remotes: &[(String, String)], resolved: &str) -> Option<(String, String)> {
    static MARK: LazyLock<Regex> = LazyLock::new(|| re(r"^remote\.(.+)\.gh-resolved\s+(\S+)$"));
    let marks: Vec<(&str, &str, String)> = resolved
        .split('\n')
        .filter_map(|line| {
            let caps = MARK.captures(line.trim())?;
            let name = caps.get(1)?.as_str();
            let url = remote_url(remotes, name)?;
            Some((name, url, caps.get(2)?.as_str().to_owned()))
        })
        .collect();
    let [(name, url, value)] = marks.as_slice() else {
        return None;
    };
    if value.as_str() == "base" {
        return Some(((*name).to_owned(), (*url).to_owned()));
    }
    let host = parse_git_remote_host(url)?.host;
    let marked_path = canonical_repository_path(value);
    remotes
        .iter()
        .find(|(_, candidate)| {
            parse_git_remote_host(candidate).is_some_and(|r| r.host == host)
                && normalize_git_remote_url(candidate)
                    .split('/')
                    .skip(1)
                    .collect::<Vec<_>>()
                    .join("/")
                    == marked_path
        })
        .cloned()
}

/// v1 `pickPrimaryRemote` (:135-153): the marked remote, else upstream, else origin, else the first by name.
fn pick_primary_remote(remotes: &[(String, String)], resolved: &str) -> Option<(String, String)> {
    if let Some(marked) = pick_marked_remote(remotes, resolved) {
        return Some(marked);
    }
    for preferred in ["upstream", "origin"] {
        if let Some(url) = remote_url(remotes, preferred) {
            return Some((preferred.to_owned(), url.to_owned()));
        }
    }
    remotes.iter().min_by(|a, b| a.0.cmp(&b.0)).cloned()
}

fn text(value: &str) -> Option<ProjectText> {
    ProjectText::parse(value).ok()
}

/// v1 `buildRepositoryOrigin` (:213-224).
fn build_repository_origin(
    origin_url: Option<&str>,
    canonical_key: &str,
) -> Option<RepositoryOrigin> {
    let origin_url = origin_url?;
    let origin_key = repository_key_from_remote(origin_url);
    if origin_key == canonical_key {
        return None;
    }
    let display_name = repository_path_of(&origin_key, origin_url);
    Some(RepositoryOrigin {
        canonical_key: text(&origin_key)?,
        remote_url: text(origin_url),
        display_name: text(&display_name),
    })
}

/// v1 `buildRepositoryIdentity` (:226-258), without `ssh -G` keys (the key URL is the remote URL).
fn build_repository_identity(
    remote_name: &str,
    remote_url: &str,
    origin_url: Option<&str>,
    root_path: Option<&str>,
) -> Option<RepositoryIdentity> {
    let canonical_key = repository_key_from_remote(remote_url);
    let provider = recognize_remote(remote_url);
    let repository_path = repository_path_of(&canonical_key, remote_url);
    let segments: Vec<&str> = repository_path
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();
    let origin = build_repository_origin(origin_url, &canonical_key);
    Some(RepositoryIdentity {
        canonical_key: text(&canonical_key)?,
        locator: RepositoryIdentityLocator {
            source: RepositoryLocatorSource::from(RepositoryLocatorSourceKnown::GitRemote),
            remote_name: text(remote_name)?,
            remote_url: text(remote_url)?,
        },
        web_url: None,
        root_path: root_path.and_then(text),
        display_name: text(&repository_path),
        provider: provider.and_then(|kind| SourceControlProviderKind::parse(kind).ok()),
        owner: segments.first().and_then(|s| text(s)),
        name: segments.last().and_then(|s| text(s)),
        origin,
    })
}

/// The identity from `git remote -v` and `git config --get-regexp ^remote\..*\.(url|gh-resolved)$` output
/// (v1 `resolveRepositoryIdentityFromCacheKey`, :375-411).
pub fn identity_from_git_output(
    remote_v: &str,
    config: &str,
    root_path: Option<&str>,
) -> Option<RepositoryIdentity> {
    let configured = parse_configured_remote_urls(config);
    let remotes = parse_remote_fetch_urls(remote_v, &configured);
    let (remote_name, remote_url) = pick_primary_remote(&remotes, config)?;
    let origin_url = remote_url_of(&remotes, "origin");
    build_repository_identity(&remote_name, &remote_url, origin_url.as_deref(), root_path)
}

fn remote_url_of(remotes: &[(String, String)], name: &str) -> Option<String> {
    remote_url(remotes, name).map(str::to_owned)
}

/// Why a read could not tell whether the folder has an identity (git missing, a timeout); the stored identity
/// stays as it is.
#[derive(Debug)]
pub struct ResolveFailed;

/// Read a folder's main checkout; None means the folder does not exist.
pub async fn resolve_main_checkout(
    git: &Git,
    cwd: &Path,
) -> Result<Option<goat2_contracts::CardCheckout>, ResolveFailed> {
    if !probe_dir(&PROBES, cwd).await? {
        return Ok(None);
    }
    let out = git
        .run(
            "repository_identity.checkout",
            cwd,
            &["rev-parse", "--show-toplevel", "--git-common-dir"],
            GitOptions {
                allow_non_zero_exit: true,
                env: NON_INTERACTIVE_ENV
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .chain(std::iter::once(("LC_ALL".into(), "C".into())))
                    .collect(),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| ResolveFailed)?;
    if !out.success() {
        if out.stderr.contains("not a git repository")
            || out.stderr.contains("must be run in a work tree")
        {
            return Ok(Some(goat2_contracts::CardCheckout { main_root: None }));
        }
        return Err(ResolveFailed);
    }
    if out.stdout_truncated || out.stdout_unfinished {
        return Err(ResolveFailed);
    }
    let mut lines = out.stdout.lines();
    let top = lines
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ResolveFailed)?
        .to_owned();
    let common = lines
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ResolveFailed)?
        .to_owned();
    let common = cwd.join(common);
    // Share the bounded detached-probe slots with directory checks: a stalled filesystem
    // cannot accumulate an unbounded number of canonicalization threads.
    {
        let mut outstanding = PROBES.outstanding.lock().unwrap_or_else(|e| e.into_inner());
        if outstanding.len() >= PROBES.max || !outstanding.insert(common.clone()) {
            return Err(ResolveFailed);
        }
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let probe = common.clone();
    let top = std::path::PathBuf::from(top);
    let outstanding = PROBES.outstanding.clone();
    if std::thread::Builder::new()
        .name("goat2-checkout-probe".into())
        .spawn(move || {
            let common = std::fs::canonicalize(&probe).unwrap_or_else(|_| probe.clone());
            let root = if common.file_name().is_some_and(|name| name == ".git") {
                common.parent().map(Path::to_path_buf).unwrap_or(top)
            } else {
                top
            };
            let result = std::fs::canonicalize(&root).unwrap_or(root);
            outstanding
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&probe);
            let _ = tx.send(result);
        })
        .is_err()
    {
        PROBES
            .outstanding
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&common);
        return Err(ResolveFailed);
    }
    let root = tokio::time::timeout(PROBE_TIMEOUT, rx)
        .await
        .map_err(|_| ResolveFailed)?
        .map_err(|_| ResolveFailed)?;
    // Plain on Windows (canonicalize-verbatim-path): clients compare it with stored project roots and show it.
    let root = goat2_engine_api::verbatim::plain_path(&root).into_owned();
    Ok(Some(goat2_contracts::CardCheckout {
        main_root: Some(root.to_str().ok_or(ResolveFailed)?.to_owned()),
    }))
}

/// The repository identity of the folder `cwd` (v1 `RepositoryIdentityResolver.resolve`): Ok(None) for a folder
/// that is not a git work tree or has no usable remote.
pub async fn resolve_repository_identity(
    git: &Git,
    cwd: &Path,
) -> Result<Option<RepositoryIdentity>, ResolveFailed> {
    // The existence check is a filesystem call: never on an async worker, bounded, and a folder
    // that does not answer fails this read instead of holding the host ([probe_dir]).
    if !probe_dir(&PROBES, cwd).await? {
        return Ok(None);
    }
    resolve_repository_identity_probed(git, cwd).await
}

/// Read an identity after the caller has already probed the folder.
pub async fn resolve_repository_identity_probed(
    git: &Git,
    cwd: &Path,
) -> Result<Option<RepositoryIdentity>, ResolveFailed> {
    let run = |operation: &'static str, dir: &Path, args: &'static [&'static str]| {
        let dir = dir.to_path_buf();
        async move {
            git.run(
                operation,
                &dir,
                args,
                GitOptions {
                    allow_non_zero_exit: true,
                    env: NON_INTERACTIVE_ENV
                        .iter()
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect(),
                    ..Default::default()
                },
            )
            .await
            .map_err(|_| ResolveFailed)
        }
    };
    let top = run(
        "repository_identity.toplevel",
        cwd,
        &["rev-parse", "--show-toplevel"],
    )
    .await?;
    if !top.success() {
        return Ok(None);
    }
    // Git appends LF on every platform; a preceding CR belongs to the path.
    let root = top
        .stdout
        .strip_suffix('\n')
        .unwrap_or(&top.stdout)
        .to_owned();
    if root.is_empty() {
        return Ok(None);
    }
    let root_dir = Path::new(&root);
    let remotes = run("repository_identity.remotes", root_dir, &["remote", "-v"]).await?;
    if !remotes.success() {
        return Ok(None);
    }
    let config = run(
        "repository_identity.config",
        root_dir,
        &["config", "--get-regexp", r"^remote\..*\.(url|gh-resolved)$"],
    )
    .await?;
    // Exits 1 when no key matches.
    let config = if config.success() {
        config.stdout
    } else {
        String::new()
    };
    Ok(identity_from_git_output(
        &remotes.stdout,
        &config,
        Some(&root),
    ))
}
/// Keeps the repository identity of every live project filled while the host runs (v1
/// `ProjectEnrichmentService`, which kept it in memory; GOAT 2 keeps it in `projects.json` so phones and peers read
/// it with the project). A project is read when it appears or its root moves, again after [POSITIVE_TTL] (or
/// [NEGATIVE_TTL] without an identity or after a failed read), at most [CONCURRENCY] at once. Ends when the
/// projects are gone.
pub async fn sync_repository_identities(
    projects: std::sync::Weak<super::Projects>,
    mut rows: tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>,
) {
    use std::collections::HashMap;
    use tokio::time::Instant;

    let git = Git::default();
    let mut due: HashMap<(goat2_contracts::ProjectId, String), Instant> = HashMap::new();
    loop {
        let live: Vec<(goat2_contracts::ProjectId, String)> = rows
            .borrow_and_update()
            .iter()
            .filter(|p| p.deleted_at.is_none())
            .map(|p| (p.id.clone(), p.workspace_root.as_str().to_owned()))
            .collect();
        due.retain(|key, _| live.contains(key));
        let now = Instant::now();
        let pending: Vec<_> = live
            .into_iter()
            .filter(|key| due.get(key).is_none_or(|at| *at <= now))
            .collect();
        let mut pending = pending.into_iter();
        let mut reads = tokio::task::JoinSet::new();
        let mut reading = HashMap::new();
        loop {
            while reads.len() < CONCURRENCY {
                let Some((id, root)) = pending.next() else {
                    break;
                };
                let git = git.clone();
                let key = (id.clone(), root.clone());
                let task = reads.spawn(async move {
                    let read = resolve_repository_identity(&git, Path::new(&root)).await;
                    (id, root, read)
                });
                reading.insert(task.id(), key);
            }
            let Some(joined) = reads.join_next_with_id().await else {
                break;
            };
            let (id, root, read) = match joined {
                Ok((task, read)) => {
                    reading.remove(&task);
                    read
                }
                // A read that panicked is retried like a failed one, never at once.
                Err(error) => {
                    if let Some(key) = reading.remove(&error.id()) {
                        due.insert(key, Instant::now() + NEGATIVE_TTL);
                    }
                    continue;
                }
            };
            let next = match read {
                Ok(identity) => {
                    let ttl = if identity.is_some() {
                        POSITIVE_TTL
                    } else {
                        NEGATIVE_TTL
                    };
                    let Some(projects) = projects.upgrade() else {
                        return;
                    };
                    let (project_id, workspace_root) = (id.clone(), root.clone());
                    let stored = tokio::task::spawn_blocking(move || {
                        projects.set_repository_identity(&project_id, &workspace_root, identity)
                    })
                    .await;
                    match stored {
                        Ok(Ok(_)) => ttl,
                        _ => NEGATIVE_TTL,
                    }
                }
                Err(ResolveFailed) => NEGATIVE_TTL,
            };
            due.insert((id, root), Instant::now() + next);
        }
        let wake = due
            .values()
            .min()
            .copied()
            .unwrap_or_else(|| Instant::now() + POSITIVE_TTL);
        tokio::select! {
            changed = rows.changed() => if changed.is_err() { return },
            () = tokio::time::sleep_until(wake) => {}
        }
    }
}

#[cfg(test)]
mod checkout_tests {
    use super::*;
    use std::path::Path;

    fn git(cwd: &Path, args: &[&str]) {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    #[tokio::test]
    async fn checkout_placement_for_worktrees() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "initial"]);
        let linked = tmp.path().join("linked");
        git(
            &main,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
        let second = tmp.path().join("second");
        git(
            &linked,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "second",
                second.to_str().unwrap(),
            ],
        );
        let git_client = Git::default();
        // Plain on Windows (R-FP-8a canonicalize-verbatim-path): no `\\?\` prefix reaches the client.
        let plain = |path: &Path| {
            goat2_engine_api::verbatim::plain_path(&std::fs::canonicalize(path).unwrap())
                .to_str()
                .unwrap()
                .to_owned()
        };
        let root = plain(&main);
        assert!(!root.starts_with(r"\\?\"), "{root}");
        for path in [&main, &linked, &second] {
            assert_eq!(
                resolve_main_checkout(&git_client, path)
                    .await
                    .unwrap()
                    .unwrap()
                    .main_root
                    .as_deref(),
                Some(root.as_str())
            );
        }
        assert_eq!(
            resolve_main_checkout(&git_client, tmp.path())
                .await
                .unwrap()
                .unwrap()
                .main_root,
            None
        );
        assert_eq!(
            resolve_main_checkout(&git_client, &tmp.path().join("missing"))
                .await
                .unwrap(),
            None
        );
        let bare = tmp.path().join("bare.git");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                "--bare",
                main.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let bare_worktree = tmp.path().join("bare-worktree");
        git(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "bare-linked",
                bare_worktree.to_str().unwrap(),
            ],
        );
        assert_eq!(
            resolve_main_checkout(&git_client, &bare_worktree)
                .await
                .unwrap()
                .unwrap()
                .main_root
                .as_deref(),
            Some(plain(&bare_worktree).as_str())
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checkout_placement_canonicalizes_symlinked_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let alias = tmp.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();
        let repo = alias.join("repo");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "initial"]);
        let bare = alias.join("bare.git");
        git(
            &alias,
            &[
                "clone",
                "-q",
                "--bare",
                repo.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        let linked = alias.join("linked");
        git(
            &bare,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "linked",
                linked.to_str().unwrap(),
            ],
        );
        for path in [&repo, &linked] {
            assert_eq!(
                resolve_main_checkout(&Git::default(), path)
                    .await
                    .unwrap()
                    .unwrap()
                    .main_root
                    .as_deref(),
                std::fs::canonicalize(path).unwrap().to_str()
            );
        }
    }
}
